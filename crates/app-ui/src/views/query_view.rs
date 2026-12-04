//! Query view (P2-3): SQL editor + execution toolbar + result bar + grid.
//!
//! Replaces the old `pages/editor/index.tsx` + `EditorToolbar.tsx` + `QueryTabs.tsx` +
//! `components/views/QueryView.tsx`, and follows design 0004
//! (`docs/design/0004_tabs_and_sql_panel.html`):
//!
//! ```text
//! +------------------------------------------------------------------+
//! | ▶ 运行 Ctrl↵ · ＋ 新标签 │ ✎ 格式化 │ LIMIT 500        [G10.duckdb] | <- 40px
//! +------------------------------------------------------------------+
//! | 1  select                                                        |
//! | 2    o.order_id, ...                         (gutter from Kit)   |
//! | 9 行                                    Ctrl↵ 执行 · 选区优先     | <- 24px rail
//! +------------------------------------------------------------------+
//! | 结果 1 ×  结果 2 ×      第 1–500 行 · 共 12,480 行 | 38 ms ‹ › ⟳ ⋯ | <- 38px
//! +------------------------------------------------------------------+
//! | grid                                                             |
//! +------------------------------------------------------------------+
//! ```
//!
//! Three behaviours kept from the old version:
//!
//! 1. run only the selection when there is one, otherwise the whole text (old `getStmt`);
//! 2. `paging_query` when limit is on (gives a total), `query` when off;
//! 3. results land in the current subtab; "run in new tab" always appends one.
//!
//! Difference: SQL text lives in `Tab.sql`, not a global `docs` map. The old build split
//! editor content and results across two stores (`docsAtom` / `subTabsAtomFamily`), so closing
//! a tab had to clear `docs` manually - missed clears leaked. It is freed with the tab now.
//!
//! **Why the result bar exists at all**: result tabs and the table's own toolbar used to be two
//! separate 32/36 px strips, so the first data row started ~100 px down. They are one 38 px bar
//! now: tabs on the left, counts / elapsed / pager on the right. `TableView` runs with
//! `Chrome::Bare` here and keeps its full toolbar when opened as a table tab.

use std::rc::Rc;

use app_service::sql_completion::SqlCompletion;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, Hsla, InteractiveElement as _, IntoElement,
  ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
  Window, div, px,
};

use crate::components::sql_editor::SqlEditor;
use crate::state::{AppState, NoticeLevel, QueryResultTab};
use crate::table_data::TableViewState;
use crate::theme;
use crate::views::table_view::{Chrome, TableView, TableViewEvent};

/// Query view. One query tab maps to one [`QueryView`].
pub struct QueryView {
  app: Entity<AppState>,
  tab_id: String,
  editor: Entity<SqlEditor>,
  /// Subtab id -> result view. One-to-one with `Tab.results`, which fixes the order.
  results: Vec<(String, Entity<TableView>)>,
  /// Active subtab.
  active_result: Option<String>,
  /// Toolbar limit switch (the old `hasLimit`, on by default).
  has_limit: bool,
  /// Running: guards against double submission.
  running: bool,
  error: Option<String>,
  /// Result chip under the pointer; reveals its ✕ without a second hover layer.
  hovered_result: Option<String>,
}

impl QueryView {
  pub fn new(
    app: Entity<AppState>,
    tab_id: impl Into<String>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let tab_id = tab_id.into();
    let (db_id, sql) = {
      let state = app.read(cx);
      let tab = state.tabs.tab(&tab_id);
      (
        tab.map(|tab| tab.db_id.clone()).unwrap_or_default(),
        tab.map(|tab| tab.sql.clone()).unwrap_or_default(),
      )
    };

    // Completion metadata is read live from this tab's source: the user might have reopened
    // a same-named db in another tab, which changes the metadata.
    let meta_source: crate::components::sql_editor::MetaSource = {
      let app = app.clone();
      let db_id = db_id.clone();
      Rc::new(move |cx: &App| app.read(cx).completion_for(&db_id))
    };

    let editor = {
      let app_for_change = app.clone();
      let tab_for_change = tab_id.clone();
      cx.new(|cx| {
        SqlEditor::new(window, cx, &sql, meta_source, move |value, cx| {
          app_for_change.update(cx, |state, cx| {
            if let Some(tab) = state.tabs.tab_mut(&tab_for_change) {
              tab.sql = value.to_string();
            }
            cx.notify();
          });
        })
      })
    };

    // The editor rail reads the line count from the editor, so this view has to repaint when
    // the editor does (the editor notifies on every caret move).
    cx.observe(&editor, |_, _, cx| cx.notify()).detach();

    Self {
      app,
      tab_id,
      editor,
      results: Vec::new(),
      active_result: None,
      has_limit: true,
      running: false,
      error: None,
      hovered_result: None,
    }
  }

  pub fn tab_id(&self) -> &str {
    &self.tab_id
  }

  /// Editor handle, exposed for keyboard tests.
  pub fn editor(&self) -> &Entity<SqlEditor> {
    &self.editor
  }

  /// Run the SQL.
  ///
  /// `new_tab = true` is the "run in new tab" button: always append a subtab, whether or not
  /// one exists; otherwise overwrite the active subtab (or create the first one).
  pub fn run(&mut self, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
    if self.running {
      return;
    }
    let Some(sql) = self.editor.read(cx).executable_sql(cx) else {
      self.report_error("没有可执行的 SQL", cx);
      return;
    };

    let (db_id, payload) = {
      let state = self.app.read(cx);
      let tab = state.tabs.tab(&self.tab_id);
      let db_id = tab.map(|tab| tab.db_id.clone()).unwrap_or_default();
      let payload = state
        .db_list
        .entry(&db_id)
        .map(|entry| entry.payload.clone());
      (db_id, payload)
    };
    // Here we only check the source is still in `db_list`: the result view performs the query
    // and resolves the same payload from `db_id` itself.
    if payload.is_none() {
      self.report_error("没有可用的数据源", cx);
      return;
    }

    // Subtab add/remove goes through `AppState`, so tabs can be restored on reopen.
    let target_result = {
      let current = self.active_result.clone();
      let has_limit = self.has_limit;
      self.app.update(cx, |state, cx| {
        let target = if new_tab || current.is_none() {
          state.tabs.push_result(&self.tab_id, &sql, has_limit)
        } else {
          let id = current.clone().unwrap_or_default();
          state
            .tabs
            .replace_result(&self.tab_id, &id, &sql, has_limit);
          Some(id)
        };
        cx.notify();
        target
      })
    };
    let Some(result_id) = target_result else {
      self.report_error("无法创建结果标签", cx);
      return;
    };

    self.running = true;
    self.error = None;
    self.active_result = Some(result_id.clone());
    cx.notify();

    // Reuse an existing result view or create a new one.
    if !self.results.iter().any(|(id, _)| id == &result_id) {
      let state = TableViewState::new_query(&db_id, &sql, self.has_limit, "结果");
      let app = self.app.clone();
      let view = cx.new(|cx| TableView::new(app, state, window, cx).with_chrome(Chrome::Bare));

      // The result view's loading is the only reliable completion signal (it owns query_seq).
      // It drives this view's `running` and error text; no polling in the outer layer.
      cx.subscribe(
        &view,
        |this: &mut Self, _, event: &TableViewEvent, cx| match event {
          TableViewEvent::Loaded { error, .. } => {
            this.running = false;
            if let Some(error) = error.clone() {
              this.report_error(error, cx);
            } else {
              this.error = None;
              cx.notify();
            }
          }
        },
      )
      .detach();

      // The bar's counts and clock are read from that view, so its notify (the 100 ms heartbeat
      // while a query runs) has to repaint this bar as well.
      cx.observe(&view, |_, _, cx| cx.notify()).detach();

      self.results.push((result_id.clone(), view));
    }

    let Some((_, view)) = self.results.iter().find(|(id, _)| id == &result_id) else {
      self.running = false;
      return;
    };
    view.update(cx, |view, cx| view.set_query(&sql, self.has_limit, cx));
  }

  /// Show the error under the result bar and record it in the notification centre.
  fn report_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
    let message = message.into();
    self.error = Some(message.clone());
    let app = self.app.clone();
    app.update(cx, |state, cx| {
      state.push_notice(NoticeLevel::Error, message);
      cx.notify();
    });
    cx.notify();
  }

  /// Format the editor content (the old toolbar "Format", via `sqlformat`).
  ///
  /// As before: only rewrite the editor text, never auto-run it.
  pub fn format_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let current = self.editor.read(cx).value(cx);
    if current.trim().is_empty() {
      return;
    }
    let formatted = app_service::sql_format::SqlFormatter::format(&current);
    self
      .editor
      .update(cx, |editor, cx| editor.set_value(&formatted, window, cx));
  }

  pub fn toggle_limit(&mut self, cx: &mut Context<Self>) {
    self.has_limit = !self.has_limit;
    cx.notify();
  }

  fn select_result(&mut self, id: &str, cx: &mut Context<Self>) {
    self.active_result = Some(id.to_string());
    let tab_id = self.tab_id.clone();
    let id = id.to_string();
    self.app.update(cx, |state, cx| {
      if let Some(tab) = state.tabs.tab_mut(&tab_id) {
        tab.active_result = Some(id);
      }
      cx.notify();
    });
    cx.notify();
  }

  fn close_result(&mut self, id: &str, cx: &mut Context<Self>) {
    self.results.retain(|(result_id, _)| result_id != id);
    let tab_id = self.tab_id.clone();
    let id = id.to_string();
    self.app.update(cx, |state, cx| {
      state.tabs.close_result(&tab_id, &id);
      cx.notify();
    });
    self.active_result = self
      .app
      .read(cx)
      .tabs
      .tab(&self.tab_id)
      .and_then(|tab| tab.active_result.clone());
    cx.notify();
  }

  fn active_view(&self) -> Option<Entity<TableView>> {
    let id = self.active_result.as_ref()?;
    self
      .results
      .iter()
      .find(|(result_id, _)| result_id == id)
      .map(|(_, view)| view.clone())
  }

  /// Switch the source bound to this query (the old toolbar Session dropdown).
  fn switch_database(&mut self, db_id: &str, cx: &mut Context<Self>) {
    let tab_id = self.tab_id.clone();
    let db_id = db_id.to_string();
    self.app.update(cx, |state, cx| {
      if let Some(tab) = state.tabs.tab_mut(&tab_id) {
        tab.db_id = db_id;
      }
      cx.notify();
    });
    // Metadata comes from `AppState`, so the editor sees the new schema on the next request;
    // old results are cleared here so nobody thinks they came from the new database.
    self.results.clear();
    self.active_result = None;
    cx.notify();
  }

  fn current_db_name(&self, cx: &App) -> String {
    let state = self.app.read(cx);
    state
      .tabs
      .tab(&self.tab_id)
      .and_then(|tab| state.db_list.entry(&tab.db_id))
      .map(|entry| entry.display_name.clone())
      .unwrap_or_else(|| "未选择数据源".into())
  }
}

impl Render for QueryView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let active = self.active_view();
    let results: Vec<QueryResultTab> = self
      .app
      .read(cx)
      .tabs
      .tab(&self.tab_id)
      .map(|tab| tab.results.clone())
      .unwrap_or_default();
    let error = self
      .error
      .clone()
      .or_else(|| active.as_ref().and_then(|view| view.read(cx).error_text()));

    gpui_kit::component::v_flex()
      .id(SharedString::from(format!("query-view-{}", self.tab_id)))
      .size_full()
      .min_h_0()
      // `Ctrl-Enter` runs the query.
      //
      // Binding on this root works even with editor focus: Kit also binds `ctrl-enter` to
      // `Enter { secondary: true }` in the `Input` context, but `keymap` returns **all**
      // matching bindings sorted by context depth, and `RunQuery` has no predicate (depth =
      // stack length, the deepest), so it dispatches and consumes the key first.
      // See `tests/ctrl_enter.rs` for the real dispatch; do not move this into the editor on
      // the intuition that "the more specific binding wins".
      .on_action(cx.listener(|this, _: &crate::RunQuery, window, cx| {
        this.run(false, window, cx);
      }))
      .on_action(cx.listener(|this, _: &crate::FormatSql, window, cx| {
        this.format_sql(window, cx);
      }))
      // Tab accepts the selected completion. Kit's menu only listens for Enter,
      // while Tab is bound to IndentInline; the global binding above is deeper,
      // so this handler runs first and either forwards an Enter or propagates.
      .on_action(
        cx.listener(|this, _: &crate::AcceptCompletion, window, cx| {
          if this.editor.read(cx).is_completion_open(cx) {
            window.dispatch_action(
              Box::new(gpui_kit::component::input::Enter {
                secondary: false,
                shift: false,
              }),
              cx,
            );
          } else {
            cx.propagate();
          }
        }),
      )
      .child(self.render_toolbar(cx))
      .child(
        // SQL editor above, result area below, with a draggable divider between.
        //
        // The old build used an 80/20 `ResizablePanelGroup`; the port fixed the editor at
        // 240px, leaving the result grid only half the window. The divider is back: editor
        // starts at 240px (same look as before), result area keeps at least 160px (bar
        // + header + two rows).
        div().flex_1().min_h_0().w_full().child(
          gpui_kit::component::v_resizable(SharedString::from(format!(
            "query-split-{}",
            self.tab_id
          )))
          .child(
            gpui_kit::component::resizable_panel()
              .size(px(240.))
              .size_range(px(96.)..Pixels::MAX)
              .child(
                div()
                  .size_full()
                  .flex()
                  .flex_col()
                  .child(
                    div()
                      .flex_1()
                      .min_h_0()
                      .px_2()
                      .pt_1()
                      .child(self.editor.clone()),
                  )
                  .child(self.render_editor_rail(cx)),
              ),
          )
          .child(
            gpui_kit::component::resizable_panel()
              .size_range(px(160.)..Pixels::MAX)
              .child(
                gpui_kit::component::v_flex()
                  .size_full()
                  .min_h_0()
                  .w_full()
                  .child(self.render_result_bar(&results, cx))
                  .when_some(error, |this, err| {
                    this.child(self.render_error_bar(err, cx))
                  })
                  .child(
                    div()
                      .flex_1()
                      .min_h_0()
                      .w_full()
                      .when_some(active, |this, view| this.child(view))
                      .when(results.is_empty(), |this| {
                        this.child(self.render_empty_results(muted, cx))
                      }),
                  ),
              ),
          ),
        ),
      )
  }
}

impl QueryView {
  /// Editor footer rail: how much text is there, and what Ctrl-Enter will do with it.
  ///
  /// The "selection wins" rule has been in `executable_sql` since P2 and was invisible in the
  /// UI; a permanent keycap hint is the cheapest honest way to state it. A live "选中 N 行"
  /// badge would need a caret-move event, which Kit 0.11 does not emit.
  fn render_editor_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let lines = self.editor.read(cx).line_count(cx);

    gpui_kit::component::h_flex()
      .h(px(24.))
      .flex_shrink_0()
      .w_full()
      .px_2()
      .text_size(px(10.5))
      .font_family(cx.theme().mono_font_family.clone())
      .text_color(muted)
      .child(div().child(format!("{lines} 行")))
      .child(div().flex_1())
      .child(
        gpui_kit::component::h_flex()
          .gap_1()
          .child(div().child("Ctrl ↵ 执行"))
          .child(self.keycap("选区优先", Hsla { a: 0.8, ..muted }, cx)),
      )
  }

  /// A 10 px keycap, for shortcut hints that must not compete with the text they explain.
  fn keycap(&self, label: &str, color: Hsla, cx: &App) -> impl IntoElement {
    div()
      .px(px(4.))
      .py(px(1.))
      .rounded(px(3.))
      .border_1()
      .border_color(Hsla { a: 0.45, ..color })
      .text_size(px(9.5))
      .font_family(cx.theme().mono_font_family.clone())
      .text_color(color)
      .child(SharedString::from(label.to_string()))
  }

  /// Execution toolbar (40 px): one primary action, two secondary, one state pill, source right.
  fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let fg = cx.theme().foreground;
    let surface = cx.theme().background;
    let hover_bg = cx.theme().sidebar_accent;
    let marker = theme::marker(cx);
    let db_name = self.current_db_name(cx);
    let running = self.running;

    gpui_kit::component::h_flex()
      .h(px(40.))
      .flex_shrink_0()
      .w_full()
      .px(px(10.))
      .gap_2()
      .border_b_1()
      .border_color(border)
      // Run: the only filled control in the panel. The keycap is part of the button, so the
      // shortcut is learned where the action is taken rather than from a tooltip.
      .child(
        div()
          .id("run-query")
          .flex_shrink_0()
          .h(px(28.))
          .px(px(11.))
          .flex()
          .items_center()
          .gap(px(6.))
          .rounded(px(5.))
          .text_size(px(12.5))
          .font_weight(gpui_kit::FontWeight::MEDIUM)
          .when(running, |this| {
            this
              .bg(hover_bg)
              .text_color(muted)
              .child(Icon::new(IconName::Play).size(px(13.)).text_color(muted))
              .child(div().child("执行中"))
          })
          .when(!running, |this| {
            this
              .bg(cx.theme().primary)
              .text_color(cx.theme().primary_foreground)
              .hover(|this| this.bg(cx.theme().primary_hover))
              .child(
                Icon::new(IconName::Play)
                  .size(px(13.))
                  .text_color(cx.theme().primary_foreground),
              )
              // No keycap here: the button stays one word wide, and the shortcut lives in the
              // editor's status rail where it does not widen a filled control.
              .child(div().child("运行"))
              .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx)))
          }),
      )
      .child(
        div()
          .id("run-query-new")
          .flex_shrink_0()
          .h(px(26.))
          .px(px(8.))
          .flex()
          .items_center()
          .gap(px(6.))
          .rounded(px(5.))
          .text_size(px(12.))
          .text_color(muted)
          .when(running, |this| this.opacity(0.5))
          .when(!running, |this| {
            this
              .hover(|this| this.bg(hover_bg).text_color(fg))
              .on_click(cx.listener(|this, _, window, cx| this.run(true, window, cx)))
          })
          .child(Icon::new(IconName::Plus).size(px(13.)).text_color(muted))
          .child(div().child("新标签")),
      )
      .child(div().w(px(1.)).h(px(18.)).flex_shrink_0().bg(border))
      .child(
        div()
          .id("format-sql")
          .flex_shrink_0()
          .h(px(26.))
          .px(px(8.))
          .flex()
          .items_center()
          .gap(px(6.))
          .rounded(px(5.))
          .text_size(px(12.))
          .text_color(muted)
          .hover(|this| this.bg(hover_bg).text_color(fg))
          .child(
            Icon::new(IconName::WandSparkles)
              .size(px(13.))
              .text_color(muted),
          )
          .child(div().child("格式化"))
          .on_click(cx.listener(|this, _, window, cx| this.format_sql(window, cx))),
      )
      // Pagination switch as a value, not an icon: swapping `Ban`/`CirclePlay` read as
      // "forbidden", which is the opposite of what the toggle means.
      .child(
        div()
          .id("toggle-limit")
          .flex_shrink_0()
          .h(px(26.))
          .px(px(9.))
          .flex()
          .items_center()
          .gap(px(6.))
          .rounded(px(5.))
          .border_1()
          .border_color(border)
          .bg(surface)
          .font_family(cx.theme().mono_font_family.clone())
          .text_size(px(11.))
          .text_color(muted)
          .hover(|this| this.bg(hover_bg))
          .child(
            div()
              .w(px(5.))
              .h(px(5.))
              .rounded(px(3.))
              .when(self.has_limit, |this| this.bg(marker))
              .when(!self.has_limit, |this| {
                this.border_1().border_color(Hsla { a: 0.6, ..muted })
              }),
          )
          .child(div().child(if self.has_limit {
            "LIMIT 500"
          } else {
            "LIMIT off"
          }))
          .on_click(cx.listener(|this, _, _, cx| this.toggle_limit(cx))),
      )
      .child(div().flex_1())
      .child({
        let dbs: Vec<(String, String)> = self
          .app
          .read(cx)
          .db_list
          .items
          .iter()
          .map(|entry| (entry.id.clone(), entry.display_name.clone()))
          .collect();
        let view = cx.entity();
        Button::new("switch-db")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Database).size(px(13.)))
          .label(SharedString::from(db_name))
          .dropdown_caret(true)
          .border_1()
          .border_color(border)
          .rounded(px(5.))
          .bg(surface)
          // The old build used a DropdownMenu plus a Session list; this uses Kit's
          // `DropdownMenu` trait, whose content is built only when opened and re-reads the
          // source list every time, so a tab never keeps a stale snapshot.
          .dropdown_menu(move |menu, _, _cx| {
            let menu = menu.label("数据源").separator();
            dbs.iter().fold(menu, |menu, (id, name)| {
              let id = id.clone();
              let view = view.clone();
              menu.item(
                PopupMenuItem::new(name.clone()).on_click(move |_, _, cx: &mut App| {
                  view.update(cx, |view, cx| view.switch_database(&id, cx));
                }),
              )
            })
          })
      })
  }

  /// The single 38 px bar above the grid: result tabs left, counts right.
  fn render_result_bar(
    &self,
    results: &[QueryResultTab],
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let fg = cx.theme().foreground;
    let danger = cx.theme().danger;
    let marker = theme::marker(cx);
    let mono = cx.theme().mono_font_family.clone();

    let view = self.active_view();
    let (start, end, total, pages, page, loading, elapsed_text, error) = match view.as_ref() {
      Some(view) => {
        let view = view.read(cx);
        let (start, end) = view.range();
        (
          start,
          end,
          view.total(),
          view.total_pages(),
          view.page(),
          view.is_loading(),
          view.elapsed_text(),
          view.error_text(),
        )
      }
      None => (0, 0, 0, 1, 1, false, None, None),
    };

    // "Never ran" is `elapsed_ms == 0` (no result yet), not "0 rows": a query that legitimately
    // returns nothing still has a duration and must say `共 0 行`.
    let never_ran = elapsed_text.is_none() && !loading;
    let range = if loading {
      String::new()
    } else if never_ran {
      "未执行".to_string()
    } else if total == 0 {
      "共 0 行".to_string()
    } else {
      format!("第 {}-{} 行 · 共 {total} 行", start + 1, end)
    };

    let chips = results.iter().map(|result| {
      let active = self.active_result.as_deref() == Some(result.id.as_str());
      let hovered = self.hovered_result.as_deref() == Some(result.id.as_str());
      let id = result.id.clone();
      let hover_id = result.id.clone();
      let close_id = result.id.clone();

      div()
        .id(SharedString::from(format!("result-tab-{}", result.id)))
        .flex_shrink_0()
        .max_w(px(200.))
        .h(px(26.))
        .pl(px(9.))
        .pr(px(5.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(5.))
        .border_1()
        .border_color(if active {
          border
        } else {
          gpui_kit::Hsla { a: 0., ..border }
        })
        .when(active, |this| {
          this
            .bg(cx.theme().tab_bar)
            .text_color(fg)
            .font_weight(gpui_kit::FontWeight::MEDIUM)
        })
        .when(!active, |this| this.text_color(muted))
        .when(!active && hovered, |this| {
          this.bg(cx.theme().sidebar_accent)
        })
        .text_size(px(12.))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
          let next = hovered.then(|| hover_id.clone());
          if this.hovered_result != next {
            this.hovered_result = next;
            cx.notify();
          }
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.select_result(&id, cx)))
        .child(
          div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(SharedString::from(result.display_name.clone())),
        )
        .child(
          div()
            .id(SharedString::from(format!("close-result-{}", result.id)))
            .w(px(16.))
            .h(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .opacity(if active || hovered { 1. } else { 0. })
            .hover(|this| {
              this
                .bg(cx.theme().secondary)
                .text_color(cx.theme().foreground)
            })
            .child(Icon::new(IconName::X).size(px(9.)))
            .on_click(cx.listener(move |this, _, _, cx| {
              cx.stop_propagation();
              this.close_result(&close_id, cx);
            })),
        )
    });

    div()
      .h(px(38.))
      .flex_shrink_0()
      .w_full()
      .px(px(10.))
      .gap_2()
      .flex()
      .flex_row()
      .items_center()
      .border_b_1()
      .border_color(border)
      .children(chips)
      .child(div().flex_1())
      .when(loading, |this| {
        this.child(
          div()
            .flex_shrink_0()
            .text_size(px(11.))
            .font_family(mono.clone())
            .text_color(muted)
            .child("执行中"),
        )
      })
      .child(
        // Empty while a query starts: the old numbers describe rows that are about to be
        // replaced, and "共 0 行" next to "执行中" reads like a failure.
        div()
          .flex_shrink_0()
          .text_size(px(11.))
          .font_family(mono.clone())
          .text_color(if error.is_some() { danger } else { muted })
          .child(SharedString::from(if error.is_some() {
            "失败".to_string()
          } else {
            range.clone()
          })),
      )
      // Always rendered, even before the first run: the slot appearing later would shove the
      // pager arrows sideways every time a result lands.
      .child(div().w(px(1.)).h(px(12.)).flex_shrink_0().bg(border))
      .when(elapsed_text.is_some(), |this| {
        this
          // Fixed width + tabular figures: `999 ms` → `1.00 s` must not shift the arrows.
          .child(
            div()
              .w(px(52.))
              .flex_shrink_0()
              .text_right()
              .text_size(px(11.))
              .font_family(mono.clone())
              .text_color(if loading { marker } else { muted })
              .child(SharedString::from(elapsed_text.clone().unwrap_or_default())),
          )
      })
      .when_some(view.clone(), |this, view| {
        let prev = view.clone();
        let next = view.clone();
        let refresh = view.clone();
        let more = view.clone();
        this
          .child(self.bar_icon(
            "result-prev",
            IconName::ChevronLeft,
            muted,
            page > 1 && !loading,
            cx,
            move |cx| prev.update(cx, |view, cx| view.goto_page(page.saturating_sub(1), cx)),
          ))
          .child(self.bar_icon(
            "result-next",
            IconName::ChevronRight,
            muted,
            page < pages,
            cx,
            move |cx| next.update(cx, |view, cx| view.goto_page(page + 1, cx)),
          ))
          .child(self.bar_icon(
            "result-refresh",
            IconName::RefreshCw,
            muted,
            !loading,
            cx,
            move |cx| refresh.update(cx, |view, cx| view.refresh(cx)),
          ))
          .child(
            Button::new("result-more")
              .ghost()
              .xsmall()
              .icon(Icon::new(IconName::Ellipsis).size(px(14.)))
              .tooltip("更多")
              .dropdown_menu(move |menu, _, cx| {
                let menu = menu.label("每页行数").separator();
                let menu = [100usize, 500, 1000].into_iter().fold(menu, |menu, n| {
                  let view = more.clone();
                  let checked = more.read(cx).per_page() == n;
                  menu.item(
                    PopupMenuItem::new(SharedString::from(format!(
                      "{}{n} 行",
                      if checked { "✓ " } else { "" }
                    )))
                    .on_click(move |_, _, cx: &mut App| {
                      view.update(cx, |view, cx| view.set_per_page(n, cx));
                    }),
                  )
                });
                let beautify_view = more.clone();
                let sql_view = more.clone();
                let export_view = more.clone();
                menu
                  .separator()
                  .item(
                    PopupMenuItem::new("浮点精度").on_click(move |_, _, cx: &mut App| {
                      beautify_view.update(cx, |view, cx| view.toggle_beautify(cx));
                    }),
                  )
                  .item(PopupMenuItem::new("查看 SQL").on_click(
                    move |_, window: &mut Window, cx: &mut App| {
                      sql_view.update(cx, |view, cx| view.open_sql_dialog(window, cx));
                    },
                  ))
                  .item(PopupMenuItem::new("导出").on_click(
                    move |_, window: &mut Window, cx: &mut App| {
                      export_view.update(cx, |view, cx| view.open_export_dialog(window, cx));
                    },
                  ))
              }),
          )
      })
  }

  /// A 22×22 icon button for the result bar. Greyed out (and inert) when `enabled` is false.
  fn bar_icon(
    &self,
    id: &'static str,
    icon: IconName,
    muted: Hsla,
    enabled: bool,
    cx: &mut Context<Self>,
    on_click: impl Fn(&mut Context<Self>) + 'static,
  ) -> impl IntoElement {
    let fg = cx.theme().foreground;
    let hover_bg = cx.theme().sidebar_accent;

    div()
      .id(id)
      .w(px(22.))
      .h(px(22.))
      .flex_shrink_0()
      .flex()
      .items_center()
      .justify_center()
      .rounded(px(4.))
      .text_color(muted)
      .when(enabled, |this| {
        this
          .hover(move |this| this.bg(hover_bg).text_color(fg))
          .on_click(cx.listener(move |_, _, _, cx| {
            on_click(cx);
            cx.notify();
          }))
      })
      .when(!enabled, |this| this.opacity(0.4))
      .child(Icon::new(icon).size(px(12.)))
  }

  /// 32 px inline error strip: the message is mono, the strip has a left rule, and the
  /// notification centre keeps a copy so dismissing it does not lose the text.
  fn render_error_bar(&self, message: String, cx: &mut Context<Self>) -> impl IntoElement {
    let danger = cx.theme().danger;
    // A 7% wash of the danger hue over the canvas: enough to set the strip apart from the grid,
    // not enough to read as a second theme colour.
    let bg = Hsla { a: 0.07, ..danger };

    gpui_kit::component::h_flex()
      .h(px(32.))
      .flex_shrink_0()
      .w_full()
      .pl(px(11.))
      .pr(px(10.))
      .gap_2()
      .bg(bg)
      .border_l_1()
      .border_color(danger)
      .text_size(px(12.))
      .text_color(danger)
      .child(
        Icon::new(IconName::CircleAlert)
          .size(px(13.))
          .text_color(danger),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .overflow_hidden()
          .whitespace_nowrap()
          .text_ellipsis()
          .font_family(cx.theme().mono_font_family.clone())
          .text_size(px(11.5))
          .child(SharedString::from(message)),
      )
      .child(
        div()
          .id("dismiss-error")
          .w(px(18.))
          .h(px(18.))
          .flex_shrink_0()
          .flex()
          .items_center()
          .justify_center()
          .rounded(px(4.))
          .opacity(0.7)
          .hover(|this| this.opacity(1.))
          .child(Icon::new(IconName::X).size(px(10.)))
          .on_click(cx.listener(|this, _, _, cx| {
            this.error = None;
            cx.notify();
          })),
      )
  }

  /// Empty result area: a hint in the top-left corner, not centred in a void.
  fn render_empty_results(&self, muted: Hsla, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;

    div()
      .size_full()
      .p(px(16.))
      .text_size(px(12.))
      .text_color(muted)
      .child(div().child("结果会显示在这里"))
      .child(
        gpui_kit::component::h_flex()
          .mt(px(8.))
          .gap_2()
          .child(self.keycap("Ctrl ↵", muted, cx))
          .child(div().child("执行"))
          .child(div().w(px(1.)).h(px(10.)).flex_shrink_0().bg(border))
          .child(self.keycap("Ctrl Shift ↵", Hsla { a: 0.8, ..muted }, cx))
          .child(div().child("在新标签执行")),
      )
  }
}

/// Shared helper for building completion metadata in `AppState` (avoids repeating field access).
pub fn completion_meta(app: &AppState, db_id: &str) -> SqlCompletion {
  app.completion_for(db_id)
}
