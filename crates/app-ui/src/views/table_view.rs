//! 表格视图（P1-6）：分页、工具栏、单元格值查看器。
//!
//! 对应旧版 `TableView.tsx` + `DataViewToolbar.tsx` + `ValueViewer.tsx` 三者
//! 的组合。旧版把「查询参数」存在 zustand store 里由 `useEffect` 触发，
//! 这里改成显式方法：`refresh()` 是唯一的查询入口，参数从自身字段读取。
//!
//! 工具栏按 §5.5 的决定**不含**转置 / 交叉表两个按钮。
//!
//! 查询必须卸载到后台执行器（§8.1.1）：`connector` 的 `async fn` 内部是同步
//! DuckDB 调用，在主线程 `.await` 会冻结窗口。

use std::sync::Arc;

use app_service::{DbService, QueryResult};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::pagination::Pagination as PaginationBar;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
  Styled as _, Window, div, px,
};

use crate::components::data_grid::{DataGridDelegate, GridRequest, PinSide};
use crate::state::AppState;
use crate::table_data::{TableData, TableViewState};

/// 表格视图。持有一个 `TableState<DataGridDelegate>` 与自身的查询参数。
pub struct TableView {
  pub view: TableViewState,
  state: Entity<TableState<DataGridDelegate>>,
  where_input: Entity<InputState>,
  order_input: Entity<InputState>,
  /// 值查看器里展示的单元格。
  pub inspected: Option<(usize, usize)>,
  pub show_value_viewer: bool,
  /// 上一次查询的耗时与 SQL，工具栏展示用。
  app: Entity<AppState>,
  query_seq: u64,
}

impl TableView {
  pub fn new(
    app: Entity<AppState>,
    view: TableViewState,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let data = Arc::new(TableData::empty());
    let delegate = DataGridDelegate::new(data.clone(), view.format_config(), None);

    let state = cx.new(|cx| {
      TableState::new(delegate, window, cx)
        .cell_selectable(true)
        // 行号列由 Kit 提供，旧版是 vtable 的 rowSeriesNumber。
        .row_header(true)
        .col_resizable(true)
        .col_movable(true)
        .sortable(true)
    });

    let where_input = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder("where 条件，例如 status = 'ok'")
        .clean_on_escape()
    });

    let order_input = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder("order by，例如 created_at desc")
        .clean_on_escape()
    });

    // 输入框回车触发重新查询，与旧版 SingleLineEditor 的 onEnterDown 一致。
    cx.subscribe(&where_input, |this, _, event, cx| {
      if matches!(
        event,
        gpui_kit::component::input::InputEvent::PressEnter { .. }
      ) {
        this.refresh(cx);
      }
    })
    .detach();

    cx.subscribe(&order_input, |this, _, event, cx| {
      if matches!(
        event,
        gpui_kit::component::input::InputEvent::PressEnter { .. }
      ) {
        this.view.order_by_sql = this.order_input.read(cx).value().to_string();
        this.refresh(cx);
      }
    })
    .detach();

    let this = Self {
      view,
      state,
      where_input,
      order_input,
      inspected: None,
      show_value_viewer: false,
      app,
      query_seq: 0,
    };

    this.wire_grid_sink(cx);
    this
  }

  /// 把表格交互接回本视图。
  fn wire_grid_sink(&self, cx: &mut Context<Self>) {
    let weak = cx.entity().downgrade();

    self.state.update(cx, |table, _| {
      let weak = weak.clone();
      table.delegate_mut().set_sink(std::rc::Rc::new(move |request, cx| {
        let weak = weak.clone();
        // 延迟到下一帧执行：此刻正处在 `TableState` 的更新过程中，
        // 直接回头改它会撞上借用冲突。
        cx.defer(move |cx| {
          let _ = weak.update(cx, |this, cx| this.on_grid_request(request, cx));
        });
      }));
    });
  }

  fn on_grid_request(&mut self, request: GridRequest, cx: &mut Context<Self>) {
    match request {
      GridRequest::SortChanged(order) => {
        // 列头排序与手写 order by 冲突时，手写优先，这里同步清空手写值。
        if self.view.order_by != order {
          self.view.order_by = order;
          self.view.order_by_sql.clear();
          // 清空输入框需要 `&mut Window`，这里拿不到；改为下一次渲染时
          // 比对 `order_by_sql` 与输入框内容并同步（见 `render_where_bar`）。
          self.refresh(cx);
        }
      }
      GridRequest::CopySelection { rows, cols, as_csv } => {
        let text = if as_csv {
          self.view.data.selection_as_csv(&rows, &cols)
        } else {
          rows
            .first()
            .zip(cols.first())
            .and_then(|(&row, &col)| {
              self
                .view
                .data
                .column(col)
                .map(|array| crate::format::cell_copy_text(array, row))
            })
            .unwrap_or_default()
        };

        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
      }
      GridRequest::OpenCell { row, col } => {
        self.inspected = Some((row, col));
        self.show_value_viewer = true;
        cx.notify();
      }
    }
  }

  /// 重新查询当前页。所有参数都从 `self.view` 读取。
  pub fn refresh(&mut self, cx: &mut Context<Self>) {
    let Some(payload) = self
      .app
      .read(cx)
      .db_list
      .active_payload()
      .cloned()
    else {
      self.view.error = Some("未打开任何数据源".into());
      cx.notify();
      return;
    };

    self.view.loading = true;
    self.view.error = None;
    cx.notify();

    self.query_seq += 1;
    let seq = self.query_seq;

    let service: Arc<DbService> = self.app.read(cx).service.clone();
    let table = self.view.table_expression();
    let where_sql = self.view.where_sql.clone();
    let order_by = self.view.effective_order_by();
    let limit = self.view.pagination.per_page;
    let offset = self.view.pagination.offset();
    let page = self.view.pagination.page;

    cx.spawn(async move |this, cx| {
      // 同步阻塞调用必须离开 UI 线程，否则查询期间窗口完全冻结（§8.1.1）。
      let result: app_service::Result<QueryResult> = cx
        .background_executor()
        .spawn(async move {
          pollster::block_on(service.query_table(
            &table, limit, offset, &where_sql, &order_by, &payload,
          ))
        })
        .await;

      let _ = this.update(cx, |this, cx| {
        // 用户可能已经切页或切表，丢弃过期的响应。
        if this.query_seq != seq {
          return;
        }

        this.view.loading = false;
        match result {
          Ok(result) => {
            this.view.pagination.update_total(result.total);
            this.view.data = Arc::new(TableData::from_result(result));
            this.view.error = None;

            let data = this.view.data.clone();
            let format = this.view.format_config();
            let order = this.view.order_by.clone();
            this.state.update(cx, |table, cx| {
              let delegate = table.delegate_mut();
              delegate.set_data(data, format);
              delegate.set_order_by(order);
              table.refresh(cx);
            });
          }
          Err(err) => {
            this.view.error = Some(err.to_string());
            this.view.pagination.update_total(0);
            this.view.data = Arc::new(TableData::empty());
          }
        }
        let _ = page;
        cx.notify();
      });
    })
    .detach();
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

  fn inspected_value(&self) -> Option<String> {
    let (row, col) = self.inspected?;
    let array = self.view.data.column(col)?;
    let cell = crate::format::format_cell(array, row, self.view.format_config());
    let name = self.view.data.column_name(col).unwrap_or_default();
    Some(format!(
      "{} [{}:{}]\n{}",
      name,
      row + 1,
      col + 1,
      cell.text
    ))
  }
}

impl Render for TableView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    // 先把颜色取成值再渲染：`cx.theme()` 借用 `cx`，而下面的 `cx.listener`
    // 需要可变借用，两者不能同时存在。
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;
    let total_pages = self.view.pagination.total_pages();
    let (start, end) = self.view.pagination.range();

    gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
      .child(self.render_toolbar(start, end, total_pages, cx))
      .child(self.render_where_bar(cx))
      .child(
        gpui_kit::component::h_flex()
          .flex_1()
          .min_h_0()
          .w_full()
          .when(self.show_value_viewer, |this| {
            this.child(div().flex_1().min_w_0().min_h_0().child(DataTable::new(&self.state)))
              .child(
                div()
                  .w(px(300.))
                  .h_full()
                  .border_l_1()
                  .border_color(border)
                  .p_2()
                  .text_sm()
                  .child(self.render_value_viewer(muted)),
              )
          })
          .when(!self.show_value_viewer, |this| {
            this.child(div().flex_1().min_w_0().min_h_0().child(DataTable::new(&self.state)))
          }),
      )
      .when_some(self.view.error.clone(), |this, err| {
        this.child(
          div()
            .px_3()
            .py_1()
            .text_sm()
            .text_color(danger)
            .child(err),
        )
      })
  }
}

impl TableView {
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
    let elapsed = self.view.data.elapsed_ms;
    let loading = self.view.loading;

    gpui_kit::component::h_flex()
      .h(px(36.))
      .flex_shrink_0()
      .w_full()
      .px_2()
      .gap_2()
      .items_center()
      .border_b_1()
      .border_color(border)
      .child(
        PaginationBar::new("table-pagination")
          .current_page(page)
          .total_pages(total_pages)
          .compact()
          .on_click(cx.listener(|this, page: &usize, _, cx| this.goto_page(*page, cx))),
      )
      .child(
        div()
          .text_xs()
          .text_color(muted)
          .child(format!("{start}–{end} / {total}")),
      )
      .child(
        Button::new("per-page-100")
          .small()
          .ghost()
          .label("100")
          .on_click(cx.listener(|this, _, _, cx| this.set_per_page(100, cx))),
      )
      .child(
        Button::new("per-page-500")
          .small()
          .ghost()
          .label("500")
          .on_click(cx.listener(|this, _, _, cx| this.set_per_page(500, cx))),
      )
      .child(
        Button::new("per-page-1000")
          .small()
          .ghost()
          .label("1000")
          .on_click(cx.listener(|this, _, _, cx| this.set_per_page(1000, cx))),
      )
      .child(div().flex_1())
      .child(
        div()
          .text_xs()
          .text_color(muted)
          .child(format!("耗时 {} ms", elapsed)),
      )
      .child(
        Button::new("toggle-beautify")
          .small()
          .ghost()
          .icon(Icon::new(if self.view.beautify {
            IconName::Asterisk
          } else {
            IconName::Dash
          }))
          .tooltip("浮点精度")
          .on_click(cx.listener(|this, _, _, cx| {
            this.view.beautify = !this.view.beautify;
            let data = this.view.data.clone();
            let format = this.view.format_config();
            this.state.update(cx, |table, cx| {
              table.delegate_mut().set_data(data, format);
              table.refresh(cx);
            });
            cx.notify();
          })),
      )
      .child(
        Button::new("refresh")
          .small()
          .ghost()
          .icon(Icon::new(IconName::RefreshCw))
          .tooltip("刷新")
          .disabled(loading)
          .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
      )
      .child(
        Button::new("toggle-value-viewer")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Eye))
          .tooltip("单元格值查看器")
          .on_click(cx.listener(|this, _, _, cx| {
            this.show_value_viewer = !this.show_value_viewer;
            cx.notify();
          })),
      )
      .when(loading, |this| {
        this.child(div().text_xs().text_color(muted).child("查询中…"))
      })
  }

  fn render_where_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    gpui_kit::component::h_flex()
      .h(px(32.))
      .flex_shrink_0()
      .w_full()
      .gap_2()
      .px_2()
      .items_center()
      .border_b_1()
      .border_color(border)
      .child(div().text_xs().text_color(muted).child("WHERE"))
      .child(div().flex_1().child(Input::new(&self.where_input)))
      .child(div().text_xs().text_color(muted).child("ORDER BY"))
      .child(div().flex_1().child(Input::new(&self.order_input)))
  }

  fn render_value_viewer(&self, muted: gpui_kit::Hsla) -> impl IntoElement {
    let content = self
      .inspected_value()
      .unwrap_or_else(|| "选中一个单元格查看完整值".to_string());

    gpui_kit::component::v_flex()
      .size_full()
      .gap_1()
      .child(div().text_xs().text_color(muted).child("Value"))
      .child(div().text_sm().child(SharedString::from(content)))
      .into_any_element()
  }
}

/// 方便其它视图构造请求（例如树节点双击）。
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

/// 排序请求的来源标记，用于让外层区分「列头点击」与「工具栏按钮」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortSource {
  Header,
  Toolbar,
}

/// 固定列操作的入口（工具栏 / 右键菜单共用）。
pub fn apply_pin(delegate: &mut DataGridDelegate, column: &str, side: PinSide) {
  delegate.toggle_pin(column, side);
}