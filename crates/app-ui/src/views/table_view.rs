//! Table view (P1-6): paging, toolbar, cell formatting.
//!
//! Combines the old `TableView.tsx` + `DataViewToolbar.tsx`. The old build kept query
//! parameters in a zustand store and triggered queries from `useEffect`; here `refresh()` is
//! the single entry point and reads the parameters from its own fields.
//!
//! Per §5.5 the toolbar has **no** transpose / pivot buttons.
//!
//! Queries must be moved to the background executor (§8.1.1): `datasource`'s `async fn`s wrap
//! synchronous DuckDB calls, so awaiting them on the main thread freezes the window.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_service::sql_format::SqlFormatter;
use app_service::{DbService, ExportFormat, QueryResult, SEPARATOR_VALUES};
use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::pagination::Pagination as PaginationBar;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme as _, FocusableExt as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
  Render, SharedString, Styled as _, Window, div, px,
};

use app_service::Text;
use app_service::i18n::Locale;

use crate::components::data_grid::{
  DataGridDelegate, GridRequest, GridSelection, HEADER_ROW_HEIGHT, PinSide, copy_rect,
};
use crate::failure::QueryFailure;
use crate::state::{AppState, NoticeBody, NoticeLevel};
use crate::table_data::{QuerySource, TableData, TableViewState};

/// Events broadcast by the table view.
///
/// One purpose only: the query view needs to know when a result came back (to clear its
/// "running…" state) and cannot read another view's private fields. An `EventEmitter` beats
/// polling `is_loading()`: polling misses the exact frame a query finishes.
#[derive(Debug, Clone)]
pub enum TableViewEvent {
  /// A query finished (successfully or not).
  ///
  /// Carries the two numbers the history row needs. They cannot be read back from the view
  /// afterwards: `elapsed_ms` is the engine's own measurement and `rows` is the total that the
  /// paging wrapper counted, and both are gone once the delegate owns the page.
  Loaded {
    error: Option<QueryFailure>,
    elapsed_ms: u64,
    rows: usize,
  },
}

/// How much chrome a table view draws for itself.
///
/// A query result used to stack two 36 px strips (result tabs + table toolbar) before the first
/// data row; design 0004 merges them into one bar owned by `QueryView`. `Bare` is that mode:
/// the grid and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chrome {
  /// Standalone table tab: paging, per-page, elapsed, export all live in its own toolbar.
  Full,
  /// Embedded in a query result: the bar above already carries those numbers.
  Bare,
}

/// Table view. Owns a `TableState<DataGridDelegate>` and its query parameters.
pub struct TableView {
  pub view: TableViewState,
  state: Entity<TableState<DataGridDelegate>>,
  /// Last query's duration and SQL, shown in the toolbar.
  app: Entity<AppState>,
  query_seq: u64,
  chrome: Chrome,
  /// When the running query started. Feeds the ticking clock in the result bar; the number the
  /// user sees after it lands is the service's own `elapsed_ms`, not this.
  started_at: Option<Instant>,
  /// Language the grid delegate was last told about; a switch pushes the new one down.
  delegate_locale: Locale,
}

impl TableView {
  pub fn new(
    app: Entity<AppState>,
    view: TableViewState,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let data = Arc::new(TableData::empty());
    let locale = app.read(cx).locale;
    let delegate = DataGridDelegate::new(data.clone(), view.format_config(), None, locale);

    let state = cx.new(|cx| {
      TableState::new(delegate, window, cx)
        .cell_selectable(true)
        // Kit's row header is an empty 12 px strip with no content hook; the row numbers are a
        // delegate-owned `#` column instead (see `DataGridDelegate::column`).
        .row_header(false)
        .col_resizable(true)
        // The header band is the multi-column selector: a sideways drag there widens the
        // selection, so it cannot also be the column-reorder handle (see
        // `DataGridDelegate::press_header`).
        .col_movable(false)
        .sortable(true)
    });

    // A language switch changes every render's inputs without touching domain state, so the
    // view repaints on any `AppState` change (design 0006 §5).
    cx.observe(&app, |_, _, cx| cx.notify()).detach();

    let this = Self {
      view,
      state,
      app,
      query_seq: 0,
      chrome: Chrome::Full,
      started_at: None,
      delegate_locale: locale,
    };

    this.wire_grid_sink(cx);
    this
  }

  /// Draw the grid without the view's own toolbar (query results, design 0004).
  pub fn with_chrome(mut self, chrome: Chrome) -> Self {
    self.chrome = chrome;
    self
  }

  /// Wire grid interactions back into this view.
  fn wire_grid_sink(&self, cx: &mut Context<Self>) {
    let weak = cx.entity().downgrade();

    self.state.update(cx, |table, _| {
      let weak = weak.clone();
      table
        .delegate_mut()
        .set_sink(std::rc::Rc::new(move |request, cx| {
          let weak = weak.clone();
          // Defer to the next frame: we are inside a `TableState` update, and mutating it
          // again right here would hit a borrow conflict.
          cx.defer(move |cx| {
            let _ = weak.update(cx, |this, cx| this.on_grid_request(request, cx));
          });
        }));
    });
  }

  fn on_grid_request(&mut self, request: GridRequest, cx: &mut Context<Self>) {
    match request {
      GridRequest::SortChanged(order) => {
        // Header click is the only sort entry point (the hand-written order by box is gone);
        // sorting runs in the database, so just update state and re-query.
        if self.view.order_by != order {
          self.view.order_by = order;
          self.refresh(cx);
        }
      }
      GridRequest::CopySelection { as_csv, cell } => self.copy_grid(as_csv, cell, cx),
    }
  }

  /// Put the grid selection on the clipboard.
  ///
  /// One cell copies its raw value - a CSV-quoted `a,b` would be a surprise when the user
  /// clicked a single cell. Anything larger (a block, a row, a column, the page) is comma
  /// separated, so it pastes into a spreadsheet as a grid, and a block that includes the header
  /// band starts with the column names.
  ///
  /// `cell` is the context menu's right-clicked cell: it wins when it sits outside the current
  /// block, because right-click does not move the selection.
  fn copy_grid(&mut self, as_csv: bool, cell: Option<(usize, usize)>, cx: &mut Context<Self>) {
    let selection = self.state.read(cx).delegate().selection();
    let rect = match (cell, selection) {
      (Some(cell), Some(selection)) if selection.contains(cell.0, cell.1) => selection,
      (Some(cell), _) => GridSelection {
        rows: (cell.0, cell.0),
        cols: (cell.1, cell.1),
        header: false,
      },
      (None, Some(selection)) => selection,
      (None, None) => return,
    };

    let (rows, cols) = copy_rect(rect);
    if rows.is_empty() || cols.is_empty() {
      return;
    }

    // A header click / the `#` corner put the header band in the block, so the clipboard leads
    // with the column names. A one-row result makes a single clicked cell look like a whole
    // column in coordinates alone, which is why this is a flag and not a row count.
    let with_header = rect.header;
    let single = !with_header && rows.len() == 1 && cols.len() == 1;
    let text = if as_csv || !single {
      self.view.data.selection_as_csv(&rows, &cols, with_header)
    } else {
      self
        .view
        .data
        .column(cols[0])
        .map(|array| crate::format::cell_copy_text(array, rows[0]))
        .unwrap_or_default()
    };

    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
  }

  /// Re-query the current page. All parameters come from `self.view`.
  ///
  /// Both data sources share this code: table views call `query_table`, query views call
  /// `paging_query`. Only the parameter assembly differs, so that is a closure and `refresh`
  /// drives everything.
  pub fn refresh(&mut self, cx: &mut Context<Self>) {
    // Table views use the source the table was opened from; query views use the tab's source.
    let payload = self
      .app
      .read(cx)
      .db_list
      .entry(&self.view.db_id)
      .map(|entry| entry.payload.clone())
      .or_else(|| self.app.read(cx).db_list.active_payload().cloned());

    let Some(payload) = payload else {
      self.view.error = Some(QueryFailure::NoSource);
      self.view.loading = false;
      cx.notify();
      return;
    };

    self.view.loading = true;
    self.view.error = None;
    self.started_at = Some(Instant::now());
    cx.notify();

    // 100 ms heartbeat for the running clock: rendering only reads `started_at`, so a repaint is
    // all it takes. The loop's own condition is `loading`, so it exits on the first frame after
    // the query lands and never keeps a task alive after that.
    cx.spawn(async move |this, cx| {
      loop {
        if !this
          .read_with(cx, |this, _| this.view.loading)
          .unwrap_or(false)
        {
          break;
        }
        cx.background_executor()
          .timer(Duration::from_millis(100))
          .await;
        if this.update(cx, |_, cx| cx.notify()).is_err() {
          break;
        }
      }
    })
    .detach();

    self.query_seq += 1;
    let seq = self.query_seq;

    let service: Arc<DbService> = self.app.read(cx).service.clone();
    let limit = self.view.pagination.per_page;
    let offset = self.view.pagination.offset();
    let source = self.view.source.clone();
    let where_sql = self.view.where_sql.clone();
    let order_by = self.view.effective_order_by();

    cx.spawn(async move |this, cx| {
      // Blocking calls must leave the UI thread, or the window freezes for the whole query (§8.1.1).
      let result: app_service::Result<QueryResult> = cx
        .background_executor()
        .spawn(async move {
          pollster::block_on(async {
            match source {
              QuerySource::Table { table, .. } => {
                let table = table_expression_for(&table);
                service
                  .query_table(&table, limit, offset, &where_sql, &order_by, &payload)
                  .await
              }
              QuerySource::Sql { sql, has_limit } => {
                // Header sorts reach statement results too: `order_by` rides on the paging wrapper
                // (see `Connection::paging_query`), so it works even when the user's SQL orders
                // or aggregates internally.
                let (limit, offset) = if has_limit {
                  (Some(limit), Some(offset))
                } else {
                  // "No limit": old semantics, fetch the whole result at once; `total` is its row
                  // count and no separate count query runs.
                  //
                  // Known risk (same as before, not introduced here): a huge result set lands in
                  // memory at once. That is what turning the limit off means; no silent truncation.
                  (None, None)
                };
                service
                  .paging_query(sql, limit, offset, &order_by, &payload)
                  .await
              }
            }
          })
        })
        .await;

      let _ = this.update(cx, |this, cx| {
        // The user may have paged or switched tables; drop stale responses.
        if this.query_seq != seq {
          return;
        }
        let locale = this.app.read(cx).locale;

        this.view.loading = false;
        // Snapshot what the history row needs before `result` is consumed by `TableData`.
        // A failure reports the wall clock of the attempt: the engine never got far enough to
        // time it, and `0 ms` next to a red "失败" would read as "instant success".
        let (elapsed_ms, rows) = match &result {
          Ok(result) => (
            u64::try_from(result.elapsed_ms).unwrap_or(u64::MAX),
            result.total,
          ),
          Err(_) => (
            this
              .started_at
              .map(|start| start.elapsed().as_millis() as u64)
              .unwrap_or(0),
            0,
          ),
        };
        match result {
          Ok(result) => {
            this.view.pagination.update_total(result.total);
            this.view.data = Arc::new(TableData::from_result(result));
            this.view.error = None;

            let data = this.view.data.clone();
            let format = this.view.format_config();
            let order = this.view.order_by.clone();
            let offset = this.view.pagination.offset();
            this.state.update(cx, |table, cx| {
              let delegate = table.delegate_mut();
              delegate.set_data(data, format);
              delegate.set_order_by(order);
              // Row numbers continue from the page start (1-based across pages).
              delegate.set_row_offset(offset);
              table.refresh(cx);
            });
          }
          Err(err) => {
            this.view.error = Some(QueryFailure::from_error(&err, locale));
            this.view.pagination.update_total(0);
            this.view.data = Arc::new(TableData::empty());
          }
        }
        cx.emit(TableViewEvent::Loaded {
          error: this.view.error.clone(),
          elapsed_ms,
          rows,
        });
        cx.notify();
      });
    })
    .detach();
  }

  pub fn is_loading(&self) -> bool {
    self.view.loading
  }

  /// Elapsed time for the result bar: ticking while the query runs, the service's own
  /// measurement once it lands. `None` before the first run.
  ///
  /// The two numbers are deliberately not the same source. A live UI-side estimate keeps the
  /// clock moving without asking the backend; the final value has to be DuckDB's, or it will not
  /// match the number the same query reports elsewhere.
  pub fn elapsed_text(&self) -> Option<String> {
    if self.view.loading {
      return self
        .started_at
        .map(|start| crate::format::format_elapsed(start.elapsed()));
    }
    (self.view.data.elapsed_ms > 0).then(|| {
      crate::format::format_elapsed(Duration::from_millis(self.view.data.elapsed_ms as u64))
    })
  }

  pub fn range(&self) -> (usize, usize) {
    self.view.pagination.range()
  }

  pub fn total(&self) -> usize {
    self.view.pagination.total
  }

  pub fn total_pages(&self) -> usize {
    self.view.pagination.total_pages()
  }

  pub fn page(&self) -> usize {
    self.view.pagination.page
  }

  pub fn per_page(&self) -> usize {
    self.view.pagination.per_page
  }

  pub fn error_text(&self) -> Option<QueryFailure> {
    self.view.error.clone()
  }

  /// Toggle float rounding (moved from the table toolbar into the result bar's "more" menu).
  pub fn toggle_beautify(&mut self, cx: &mut Context<Self>) {
    self.view.beautify = !self.view.beautify;
    self.apply_format(cx);
  }

  /// The float setting as one value: `Some(digits)` = round to that many decimals, `None` = show
  /// the raw value. The two fields exist because the old toolbar had a switch *and* a number;
  /// the menu shows them as one choice.
  pub fn float_precision(&self) -> Option<usize> {
    self.view.float_precision()
  }

  /// Pick the float setting; returns whether anything changed (so the grid is only refreshed
  /// when it has to be).
  pub fn set_float_precision(&mut self, precision: Option<usize>, cx: &mut Context<Self>) {
    if self.view.set_float_precision(precision) {
      self.apply_format(cx);
    }
  }

  /// Re-apply the formatting settings to the grid. Display only: no re-query.
  fn apply_format(&mut self, cx: &mut Context<Self>) {
    let data = self.view.data.clone();
    let format = self.view.format_config();
    self.state.update(cx, |table, cx| {
      table.delegate_mut().set_data(data, format);
      table.refresh(cx);
    });
    cx.notify();
  }

  /// Query view only: replace the SQL and reset paging to page 1.
  pub fn set_query(&mut self, sql: &str, has_limit: bool, cx: &mut Context<Self>) {
    self.view.source = QuerySource::Sql {
      sql: sql.to_string(),
      has_limit,
    };
    self.view.pagination = Default::default();
    self.view.where_sql.clear();
    self.view.order_by_sql.clear();
    self.view.order_by = None;
    self.refresh(cx);
  }

  pub fn set_per_page(&mut self, per_page: usize, cx: &mut Context<Self>) {
    if self.view.pagination.set_per_page(per_page) {
      self.refresh(cx);
    }
  }

  pub fn goto_page(&mut self, page: usize, cx: &mut Context<Self>) {
    if self.view.pagination.set_page(page) {
      self.refresh(cx);
    }
  }
}

impl gpui_kit::EventEmitter<TableViewEvent> for TableView {}

impl Render for TableView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    // Read colours into values first: `cx.theme()` borrows `cx`, and the `cx.listener` calls
    // below need it mutably - the two cannot coexist.
    let danger = cx.theme().danger;
    let total_pages = self.view.pagination.total_pages();
    let (start, end) = self.view.pagination.range();

    // The grid draws its own empty state, and the delegate is the only place that has the
    // language for it.
    let locale = self.app.read(cx).locale;
    if locale != self.delegate_locale {
      self.delegate_locale = locale;
      self
        .state
        .update(cx, |table, _| table.delegate_mut().set_locale(locale));
    }

    gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
      // `Bare`: the query result bar above already shows paging / elapsed / export, so drawing
      // this view's own toolbar would stack two strips before the first row (design 0004).
      .when(self.chrome == Chrome::Full, |this| {
        this.child(self.render_toolbar(start, end, total_pages, cx))
      })
      .child(
        // This must be a **default cross-axis** container, not `h_flex()`: the latter centres
        // its children on the cross axis (see gpui-base `styled.rs`), leaving the table with the
        // header height only and not a single data row - exactly the "100 rows but blank screen"
        // bug. `tests/query_grid_render.rs` pins this.
        div()
          .id("grid-host")
          .flex_1()
          .min_h_0()
          .w_full()
          .h_full()
          // `Ctrl-C` copies the selection. The binding is scoped to the table's own key
          // context, so it reaches this handler only while the grid holds focus.
          .on_action(cx.listener(|this, _: &crate::CopyGridSelection, _, cx| {
            this.copy_grid(false, None, cx);
          }))
          // The header stacks the column name over its type, so it needs more than the body
          // row's 32 px; without this the type line is clipped by the header cell.
          .child(self.grid()),
      )
      .when_some(self.view.error.clone(), |this, err| {
        // In a query result the error is QueryView's error block; repeating it here would
        // render the same message twice.
        let locale = self.app.read(cx).locale;
        this.when(self.chrome == Chrome::Full, |this| {
          this.child(
            div()
              .px_3()
              .py_1()
              .text_sm()
              .text_color(danger)
              .child(SharedString::from(err.detail(locale))),
          )
        })
      })
  }
}

impl TableView {
  /// The grid element, with every flag this view pins.
  ///
  /// Split out of `render` so the headless tests can read the flags back: Kit's focus ring only
  /// exists inside Kit's own render pass, so there is no id to look for.
  ///
  /// `focus_ring(false)`: Kit draws the ring as a brass band *outside* the table's border, gated
  /// on "the last input was a keyboard". `Ctrl-C` is the grid's only keyboard gesture and the
  /// selection rectangle already shows where it will land, so the ring only ever appeared as a
  /// frame materialising around the whole table on a keypress - noise, not information.
  pub fn grid(&self) -> DataTable<DataGridDelegate> {
    DataTable::new(&self.state)
      .header_row_height(HEADER_ROW_HEIGHT)
      .focus_ring(false)
  }

  fn render_toolbar(
    &self,
    start: usize,
    end: usize,
    total_pages: usize,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let page = self.view.pagination.page;
    let total = self.view.pagination.total;
    let per_page = self.view.pagination.per_page;
    let elapsed = self.view.data.elapsed_ms;
    let loading = self.view.loading;
    let locale = self.app.read(cx).locale;

    // Say it in words: `0-100 / 100` reads as neither "which rows" nor "which page".
    let range = if total == 0 {
      locale.text(Text::ZeroRows).to_string()
    } else {
      locale.row_range(start, end, total)
    };

    gpui_kit::component::h_flex()
      .h(px(36.))
      .flex_shrink_0()
      .w_full()
      .px_2()
      .gap_2()
      .items_center()
      .border_b_1()
      .border_color(border)
      // No pager on a single page: two arrows that never respond are just noise.
      .when(total_pages > 1, |this| {
        this.child(
          PaginationBar::new("table-pagination")
            .current_page(page)
            .total_pages(total_pages)
            .compact()
            .on_click(cx.listener(|this, page: &usize, _, cx| this.goto_page(*page, cx))),
        )
      })
      .child(div().text_xs().text_color(muted).child(range))
      .child(
        gpui_kit::component::h_flex()
          .gap_1()
          .child(
            div()
              .text_xs()
              .text_color(muted)
              .child(locale.text(Text::PerPage)),
          )
          .children([100usize, 500, 1000].map(|n| {
            // The active page size needs a selected state, or all three buttons look the same.
            let button = Button::new(SharedString::from(format!("per-page-{n}")))
              .small()
              .label(SharedString::from(n.to_string()))
              .on_click(cx.listener(move |this, _, _, cx| this.set_per_page(n, cx)));
            if per_page == n {
              button.secondary()
            } else {
              button.ghost()
            }
          })),
      )
      .child(div().flex_1())
      .child(
        div()
          .text_xs()
          .text_color(muted)
          .child(locale.elapsed(elapsed)),
      )
      .child(
        Button::new("toggle-beautify")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Sigma))
          .tooltip(if self.view.beautify {
            locale.text(Text::FloatPrecisionTruncated)
          } else {
            locale.text(Text::FloatPrecisionExact)
          })
          .on_click(cx.listener(|this, _, _, cx| this.toggle_beautify(cx))),
      )
      .child(
        Button::new("refresh")
          .small()
          .ghost()
          .icon(Icon::new(IconName::RefreshCw))
          .tooltip(locale.text(Text::Refresh))
          .disabled(loading)
          .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
      )
      // SQL: the old build used a hover card; a button opening a read-only editor also fixes
      // the old problem of long SQL being clipped inside the card.
      .child(
        Button::new("show-sql")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Code))
          .tooltip(locale.text(Text::ViewSql))
          .disabled(self.view.data.sql.is_none())
          .on_click(cx.listener(|this, _, window, cx| this.open_sql_dialog(window, cx))),
      )
      .child(
        Button::new("export")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Download))
          .tooltip(locale.text(Text::Export))
          .on_click(cx.listener(|this, _, window, cx| this.open_export_dialog(window, cx))),
      )
      .when(loading, |this| {
        this.child(
          div()
            .text_xs()
            .text_color(muted)
            .child(locale.text(Text::Querying)),
        )
      })
  }

  /// Open the "view SQL" dialog.
  ///
  /// Uses `WindowExt::open_dialog` rather than a new window: the content is one-shot and needs
  /// no lifecycle. The builder is an `Fn` (it may re-run when the dialog repaints), so it can
  /// only borrow captured values; anything moved into a child closure must be cloned per frame.
  ///
  /// The statement is shown in a read-only `Textarea`, not a plain text `div`: a `div` lays the
  /// whole string out on every frame, so the entrance animation stutters on long statements
  /// (measured on a 1200-line query: ~29 ms/draw in a dev build, ~4 ms in release, against
  /// ~3 ms / ~0.5 ms for the textarea, which only lays out visible rows). `readonly` keeps the
  /// normal look and still allows selecting and copying.
  pub fn open_sql_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::input::{Textarea, TextareaState};

    let Some(sql) = self.view.data.sql.clone() else {
      return;
    };

    // Fit the content, up to the old 420 px ceiling (16 rows at the editor's line height).
    let rows = sql.lines().count().clamp(3, 16);
    let body = cx.new(|cx| {
      TextareaState::new(window, cx)
        .rows(rows)
        .default_value(sql.clone())
    });
    let copy_text: SharedString = sql.into();
    let app = self.app.clone();
    let copy_button = cx.new(|_| CopyButton::new(app, copy_text));

    window.open_dialog(cx, move |dialog, _, _| {
      let body = body.clone();
      let copy_button = copy_button.clone();
      dialog
        .title("SQL")
        .w(px(720.))
        .content(move |content, _, _| content.child(Textarea::new(&body).readonly(true).w_full()))
        .footer(
          gpui_kit::component::h_flex()
            .gap_2()
            .justify_end()
            .w_full()
            .child(copy_button),
        )
    });
  }

  /// Open the export dialog (P2-4).
  ///
  /// The old `ExportFileDialog.tsx` used react-hook-form + zod. This uses Kit's `Dialog` with
  /// `InputState` / `TextareaState` / `SelectState`, and validation degrades to checking each
  /// field on confirm - no extra framework needed (§8.4's recommendation).
  ///
  /// Key point (see `WindowExt::open_dialog`): **entities must exist before opening**. Calling
  /// `cx.new` inside the builder would hand out a new `InputState` on every repaint and lose
  /// what the user typed, so the state is built first and moved into the closure.
  pub fn open_export_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    use gpui_kit::component::IndexPath;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::input::TextareaState;
    use gpui_kit::component::select::{SearchableVec, Select, SelectState};
    use std::cell::Cell;

    let db_id = self.view.db_id.clone();
    let initial_sql = self
      .view
      .data
      .sql
      .clone()
      .map(|sql| SqlFormatter::strip_paging_wrapper(&sql).into_owned())
      .unwrap_or_default();
    let suggested = format!("{}.csv", sanitize_file_stem(&self.view.display_name));

    let locale = self.app.read(cx).locale;
    let path_input = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder(locale.text(Text::ExportPathPlaceholder))
        .default_value(suggested)
    });
    let sql_input = cx.new(|cx| {
      TextareaState::new(window, cx)
        .placeholder(locale.text(Text::SqlPlaceholder))
        .rows(6)
        .default_value(initial_sql.clone())
    });
    let format_select = cx.new(|cx| {
      let items = SearchableVec::new(export_format_items());
      // CSV is preselected: it matches the suggested file name and is the only format with a
      // second field, so "type the path, press 导出" works without opening a dropdown.
      SelectState::new(items, Some(IndexPath::default()), window, cx)
    });
    // Values come from the service layer; their names are UI text (design 0006 §6). Built
    // outside `cx.new` because the builder must not capture `self`.
    let separator_items = export_separator_items(locale);
    let separator_select = cx.new(|cx| {
      let items = SearchableVec::new(separator_items);
      // Comma is the CSV default, so it comes preselected too.
      SelectState::new(items, Some(IndexPath::default()), window, cx)
    });

    // Focus once: only the first build focuses the path input.
    let focus_once = Rc::new(Cell::new(true));
    let service = self.app.read(cx).service.clone();
    let app = self.app.clone();
    let payload = self
      .app
      .read(cx)
      .db_list
      .entry(&db_id)
      .map(|entry| entry.payload.clone());
    let fallback_sql = initial_sql;

    window.open_dialog(cx, move |dialog, window, cx| {
      if focus_once.replace(false) {
        path_input.update(cx, |state, cx| state.focus(window, cx));
      }

      // Hand each frame its own handle copies: the builder is an `Fn` and cannot move captured
      // values out; `Entity` clones are cheap.
      let (p, s, f, sep) = (
        path_input.clone(),
        sql_input.clone(),
        format_select.clone(),
        separator_select.clone(),
      );

      dialog
        .title(locale.text(Text::ExportTitle))
        .w(px(680.))
        .content(move |content, _, cx| {
          let muted = cx.theme().muted_foreground;
          // The separator only means something for CSV; showing it for parquet/xlsx suggests it
          // would affect those formats.
          let csv = f.read(cx).selected_value().map(String::as_str) == Some("csv");
          content
            .child(
              gpui_kit::component::v_flex()
                .gap_2()
                .w_full()
                .child(field_label(locale.text(Text::FilePath), muted))
                .child(Input::new(&p)),
            )
            .child(
              gpui_kit::component::v_flex()
                .gap_2()
                .w_full()
                .child(field_label(locale.text(Text::SqlOptional), muted))
                .child(gpui_kit::component::input::Textarea::new(&s)),
            )
            .child(
              gpui_kit::component::h_flex()
                .gap_4()
                .w_full()
                .child(
                  gpui_kit::component::v_flex()
                    .flex_1()
                    .gap_2()
                    .child(field_label(locale.text(Text::FormatLabel), muted))
                    .child(Select::new(&f).w_full()),
                )
                .when(csv, |this| {
                  this.child(
                    gpui_kit::component::v_flex()
                      .flex_1()
                      .gap_2()
                      .child(field_label(locale.text(Text::Separator), muted))
                      .child(Select::new(&sep).w_full()),
                  )
                }),
            )
        })
        .footer(
          gpui_kit::component::h_flex()
            .w_full()
            .gap_2()
            .justify_end()
            .child(
              Button::new("export-cancel")
                .small()
                .label(locale.text(Text::Cancel))
                .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
              Button::new("export-ok")
                .small()
                .primary()
                .label(locale.text(Text::Export))
                .on_click({
                  let (p, s, f, sep) = (
                    path_input.clone(),
                    sql_input.clone(),
                    format_select.clone(),
                    separator_select.clone(),
                  );
                  let service = service.clone();
                  let app = app.clone();
                  let payload = payload.clone();
                  let fallback_sql = fallback_sql.clone();
                  move |_, window, cx| {
                    let app = app.clone();
                    let file = p.read(cx).value().to_string();
                    if file.trim().is_empty() {
                      app.update(cx, |state, cx| {
                        state
                          .push_notice(NoticeLevel::Error, NoticeBody::sentence(Text::EmptyPath));
                        cx.notify();
                      });
                      return;
                    }
                    let sql = match s.read(cx).value().to_string() {
                      text if text.trim().is_empty() => fallback_sql.clone(),
                      text => text,
                    };
                    if sql.trim().is_empty() {
                      app.update(cx, |state, cx| {
                        state.push_notice(
                          NoticeLevel::Error,
                          NoticeBody::sentence(Text::NoExportableSql),
                        );
                        cx.notify();
                      });
                      return;
                    }
                    let format = f.read(cx).selected_value().cloned();
                    // Same rule as the field: only CSV carries a separator.
                    let separator = sep
                      .read(cx)
                      .selected_value()
                      .filter(|_| format.as_deref() == Some("csv"))
                      .cloned();

                    let Some(payload) = payload.clone() else {
                      app.update(cx, |state, cx| {
                        state.push_notice(
                          NoticeLevel::Error,
                          NoticeBody::sentence(Text::NoSourceAvailable),
                        );
                        cx.notify();
                      });
                      return;
                    };

                    window.close_dialog(cx);

                    let service = service.clone();
                    cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| {
                      let result = cx
                        .background_executor()
                        .spawn(async move {
                          pollster::block_on(service.export(
                            &sql,
                            &file,
                            format.as_deref(),
                            separator.as_deref(),
                            &payload,
                          ))
                        })
                        .await;

                      app.update(cx, |state, cx| match result {
                        Ok(summary) => state.set_status(
                          crate::state::StatusLine::Exported {
                            path: summary.path,
                            millis: summary.elapsed_ms,
                          },
                          cx,
                        ),
                        Err(err) => {
                          let locale = state.locale;
                          state.set_status(
                            crate::state::StatusLine::failed(Text::ExportFailed, &err, locale),
                            cx,
                          );
                          state.push_notice(
                            NoticeLevel::Error,
                            NoticeBody::failed(Text::ExportFailed, &err, locale),
                          );
                          cx.notify();
                        }
                      });
                    })
                    .detach();
                  }
                }),
            ),
        )
    });
  }
}

/// Convenience constructor for other views (e.g. a tree node double-click).
pub fn open_table(
  app: Entity<AppState>,
  db_id: &str,
  table: &str,
  schema: Option<&str>,
  display_name: &str,
  window: &mut Window,
  cx: &mut App,
) -> (Entity<TableView>, String) {
  let tab_id = app.update(cx, |state, cx| {
    let id = state.tabs.open_table(db_id, table, schema, display_name);
    cx.notify();
    id
  });

  let view_state = TableViewState::new(db_id, table, schema, display_name);
  let entity = cx.new(|cx| TableView::new(app, view_state, window, cx));
  entity.update(cx, |view, cx| view.refresh(cx));

  (entity, tab_id)
}

fn field_label(text: &'static str, color: gpui_kit::Hsla) -> impl IntoElement {
  div().text_xs().text_color(color).child(text)
}

/// Default file name from the display name: strip path separators and Windows-illegal characters.
fn sanitize_file_stem(display_name: &str) -> String {
  let stem: String = display_name
    .chars()
    .map(|c| match c {
      '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
      c => c,
    })
    .collect();
  let stem = stem.trim().trim_matches('.');
  if stem.is_empty() {
    "export".to_string()
  } else {
    stem.to_string()
  }
}

/// `csv` / `parquet` / `xlsx` paths must be wrapped in table functions, or SQL reads them as
/// identifiers.
///
/// Same rule as [`TableViewState::table_expression`]; extracted so `refresh`'s closure does
/// not need `&self`.
fn table_expression_for(table: &str) -> String {
  let lower = table.to_lowercase();
  if lower.ends_with(".csv") {
    format!("read_csv_auto('{table}', union_by_name=true)")
  } else if lower.ends_with(".parquet") {
    format!("read_parquet('{table}', union_by_name=true)")
  } else if lower.ends_with(".xlsx") {
    format!("read_xlsx('{table}', all_varchar=true)")
  } else {
    table.to_string()
  }
}

/// One row of the export dialog's separator picker.
///
/// The label is translated and the value is the byte the writer uses. They used to be glued into
/// one `"{value}\u{1}{label}"` string, which the dropdown then rendered verbatim (`,逗号,`).
#[derive(Clone)]
struct SeparatorItem {
  label: SharedString,
  value: String,
}

/// Export formats in dropdown order. CSV comes first: it is the default, and it is the only
/// format with a second field (the separator).
fn export_format_items() -> Vec<String> {
  [ExportFormat::Csv, ExportFormat::Parquet, ExportFormat::Xlsx]
    .iter()
    .map(|format| format.as_str().to_string())
    .collect()
}

/// The separator choices, translated. Values come from the service layer; the names are UI text
/// (design 0006 §6).
fn export_separator_items(locale: Locale) -> Vec<SeparatorItem> {
  let labels = [
    Text::SeparatorComma,
    Text::SeparatorPipe,
    Text::SeparatorSemicolon,
    Text::SeparatorCaret,
    Text::SeparatorTab,
  ];
  SEPARATOR_VALUES
    .iter()
    .zip(labels)
    .map(|(value, key)| SeparatorItem {
      label: SharedString::from(locale.text(key)),
      value: value.to_string(),
    })
    .collect()
}

impl gpui_kit::component::searchable_list::SearchableListItem for SeparatorItem {
  type Value = String;

  fn title(&self) -> SharedString {
    self.label.clone()
  }

  fn value(&self) -> &String {
    &self.value
  }

  fn matches(&self, query: &str) -> bool {
    // Search the label and the raw character: "逗号" and "," both find it.
    let query = query.to_lowercase();
    self.label.to_lowercase().contains(&query) || self.value.to_lowercase().contains(&query)
  }
}

/// The "view SQL" dialog's copy button.
///
/// A separate entity, not a flag read during render: the dialog's builder re-runs every frame but
/// owns no state, so only an entity can `cx.notify()` itself and undo the label on a timer.
struct CopyButton {
  app: Entity<AppState>,
  text: SharedString,
  copied: bool,
}

impl CopyButton {
  fn new(app: Entity<AppState>, text: SharedString) -> Self {
    Self {
      app,
      text,
      copied: false,
    }
  }

  /// How long the button wears "copied" before going back to "copy".
  const FEEDBACK: Duration = Duration::from_millis(1500);

  fn copy(&mut self, cx: &mut Context<Self>) {
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(self.text.to_string()));
    self.copied = true;
    cx.notify();

    // Feedback only: if the dialog is gone the update fails and there is nothing left to undo.
    cx.spawn(async move |this, cx| {
      cx.background_executor().timer(Self::FEEDBACK).await;
      let _ = this.update(cx, |this, cx| this.expire(cx));
    })
    .detach();
  }

  /// Undo the confirmation. Split out of the timer so the state flip can be tested without
  /// waiting out a real timer (the harness does not advance the clock this one waits on).
  fn expire(&mut self, cx: &mut Context<Self>) {
    if self.copied {
      self.copied = false;
      cx.notify();
    }
  }
}

impl Render for CopyButton {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let locale = self.app.read(cx).locale;
    // `min_w` keeps the footer from shifting when the label grows for a second and a half.
    Button::new("copy-sql")
      .small()
      .min_w(px(72.))
      .label(locale.text(if self.copied {
        Text::Copied
      } else {
        Text::Copy
      }))
      .on_click(cx.listener(|this, _, _, cx| this.copy(cx)))
  }
}

/// Origin marker for sort requests, so the outer layer can tell header clicks from toolbar buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortSource {
  Header,
  Toolbar,
}

/// Entry point for pin operations (shared by toolbar and context menu).
pub fn apply_pin(delegate: &mut DataGridDelegate, column: &str, side: PinSide) {
  delegate.toggle_pin(column, side);
}

#[cfg(test)]
mod tests {
  use super::{CopyButton, SeparatorItem};
  use crate::state::AppState;
  use gpui_kit::component::searchable_list::SearchableListItem as _;
  use gpui_kit::{AppContext as _, SharedString, TestAppContext};

  /// The picker shows the translated label, and its search box finds the row by either the label
  /// or the raw character (the old glued `"{value}\u{1}{label}"` row showed both at once).
  #[test]
  fn separator_items_show_one_label_and_search_by_both() {
    let comma = SeparatorItem {
      label: SharedString::from("逗号"),
      value: ",".to_string(),
    };
    assert_eq!(comma.title().as_ref(), "逗号");
    assert_eq!(comma.value(), ",");
    assert!(comma.matches("逗"));
    assert!(comma.matches(","));
    assert!(!comma.matches("分号"));
  }

  /// 打开对话框就有值可选: 格式 = csv, 分隔符 = 逗号. 两个下拉的触发器不再显示 "Please
  /// select", 而分隔符字段的显隐正是读 `selected_value()` 判断的, 所以这个值必须第一帧就在.
  #[gpui_kit::test]
  fn export_dialog_starts_on_csv_and_comma(cx: &mut TestAppContext) {
    use gpui_kit::component::IndexPath;
    use gpui_kit::component::select::{SearchableVec, SelectState};

    struct Blank;
    impl gpui_kit::Render for Blank {
      fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
      ) -> impl gpui_kit::IntoElement {
        gpui_kit::div()
      }
    }

    let (_root, _cx) = cx.add_window_view(|window, cx| {
      let format_select = cx.new(|cx| {
        SelectState::new(
          SearchableVec::new(super::export_format_items()),
          Some(IndexPath::default()),
          window,
          cx,
        )
      });
      let separator_select = cx.new(|cx| {
        SelectState::new(
          SearchableVec::new(super::export_separator_items(
            app_service::i18n::Locale::ZhHans,
          )),
          Some(IndexPath::default()),
          window,
          cx,
        )
      });

      assert_eq!(
        format_select.read(cx).selected_value().map(String::as_str),
        Some("csv"),
        "格式默认必须选中 csv, 否则触发器显示 Please select"
      );
      assert_eq!(
        separator_select
          .read(cx)
          .selected_value()
          .map(String::as_str),
        Some(","),
        "分隔符默认必须选中逗号"
      );
      Blank
    });
  }

  /// The label is the only feedback the dialog has: the click flips it at once, and the flip is
  /// undoable (the timer in `copy` calls exactly this).
  #[gpui_kit::test]
  fn the_copy_button_confirms_then_resets(cx: &mut TestAppContext) {
    let app = cx.update(|cx| cx.new(AppState::new));
    let button = cx.update(|cx| cx.new(|_| CopyButton::new(app, SharedString::from("select 1"))));
    assert!(!button.read_with(cx, |button, _| button.copied));

    cx.update(|cx| button.update(cx, |button, cx| button.copy(cx)));
    assert!(
      button.read_with(cx, |button, _| button.copied),
      "点完复制必须立刻变成「复制成功」"
    );

    // The timer itself is real time and the harness does not advance it; `expire` is what it
    // calls, so the state flip is covered here and the wiring sits one place above.
    cx.update(|cx| button.update(cx, |button, cx| button.expire(cx)));
    assert!(
      !button.read_with(cx, |button, _| button.copied),
      "提示是临时的, 到点要自己换回「复制」"
    );
    // Firing twice is a no-op.
    cx.update(|cx| button.update(cx, |button, cx| button.expire(cx)));
    assert!(!button.read_with(cx, |button, _| button.copied));
  }
}
