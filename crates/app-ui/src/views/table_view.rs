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

use std::rc::Rc;
use std::sync::Arc;

use app_service::sql_format::SqlFormatter;
use app_service::{DbService, QueryResult};
use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::pagination::Pagination as PaginationBar;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
  Styled as _, Window, div, px,
};

use crate::components::data_grid::{DataGridDelegate, GridRequest, PinSide};
use crate::state::AppState;
use crate::table_data::{QuerySource, TableData, TableViewState};

/// 表格视图对外广播的事件。
///
/// 只有一处用途：查询视图需要知道结果是否已经回来（决定工具栏的
/// 「执行中…」何时消失），而它不能读别人的私有字段。用 `EventEmitter`
/// 比让外层轮询 `is_loading()` 更可靠——轮询拿不到「刚好完成」的那一帧。
#[derive(Debug, Clone)]
pub enum TableViewEvent {
  /// 一次查询结束（成功或失败）。
  Loaded { error: Option<String> },
}

/// 表格视图。持有一个 `TableState<DataGridDelegate>` 与自身的查询参数。
pub struct TableView {
  pub view: TableViewState,
  state: Entity<TableState<DataGridDelegate>>,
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

    let this = Self {
      view,
      state,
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
      table
        .delegate_mut()
        .set_sink(std::rc::Rc::new(move |request, cx| {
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
        // 列头排序是唯一的排序入口（手写 order by 输入框已随工具栏精简移除），
        // 排序要回数据库执行，所以这里只改状态并重新查询。
        if self.view.order_by != order {
          self.view.order_by = order;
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
    }
  }

  /// 重新查询当前页。所有参数都从 `self.view` 读取。
  ///
  /// 两条数据来源共用同一段代码：表视图调 `query_table`，查询视图调
  /// `query` / `paging_query`。差异只在「怎么把参数拼成一次 service 调用」，
  /// 所以放进闭包里由 `refresh` 统一驱动。
  pub fn refresh(&mut self, cx: &mut Context<Self>) {
    // 表视图用「打开该表的那个数据源」；查询视图用标签绑定的数据源。
    let payload = self
      .app
      .read(cx)
      .db_list
      .entry(&self.view.db_id)
      .map(|entry| entry.payload.clone())
      .or_else(|| self.app.read(cx).db_list.active_payload().cloned());

    let Some(payload) = payload else {
      self.view.error = Some("未打开任何数据源".into());
      self.view.loading = false;
      cx.notify();
      return;
    };

    self.view.loading = true;
    self.view.error = None;
    cx.notify();

    self.query_seq += 1;
    let seq = self.query_seq;

    let service: Arc<DbService> = self.app.read(cx).service.clone();
    let limit = self.view.pagination.per_page;
    let offset = self.view.pagination.offset();
    let source = self.view.source.clone();
    let where_sql = self.view.where_sql.clone();
    let order_by = self.view.effective_order_by();

    cx.spawn(async move |this, cx| {
      // 同步阻塞调用必须离开 UI 线程，否则查询期间窗口完全冻结（§8.1.1）。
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
                if has_limit {
                  service.paging_query(sql, limit, offset, &payload).await
                } else {
                  // 「不限制」：沿用旧版语义，整段结果一次取回，`total` 即行数。
                  // `DuckDbConnection::query` 忽略 limit/offset，所以这里传 0 与
                  // 传 per_page 等价——差别只在意图表达。
                  //
                  // 已知风险（与旧版一致，非本次引入）：超大结果集会一次性
                  // 进内存。这是用户显式关掉 limit 的后果，不做静默截断。
                  service.query(sql, 0, 0, &payload).await
                }
              }
            }
          })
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
        cx.emit(TableViewEvent::Loaded {
          error: this.view.error.clone(),
        });
        cx.notify();
      });
    })
    .detach();
  }

  pub fn is_loading(&self) -> bool {
    self.view.loading
  }

  /// 查询视图用：换一段 SQL 并把分页复位到第一页。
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
    // 先取成值再渲染：`cx.theme()` 借用 `cx`，而下面的 `cx.listener`
    // 需要可变借用，两者不能同时存在。
    let danger = cx.theme().danger;
    let total_pages = self.view.pagination.total_pages();
    let (start, end) = self.view.pagination.range();

    gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
      .child(self.render_toolbar(start, end, total_pages, cx))
      .child(
        // 这里必须是**默认交叉轴**的容器，不能用 `h_flex()`：后者会在交叉轴
        // 居中子元素（见 gpui-base `styled.rs` 的注释），表格因此只拿到表头
        // 高度，数据行一行都画不出来——这正是「查到 100 行但界面空白」的原因。
        // `tests/query_grid_render.rs` 钉住了这个行为。
        div()
          .flex_1()
          .min_h_0()
          .w_full()
          .h_full()
          .child(DataTable::new(&self.state)),
      )
      .when_some(self.view.error.clone(), |this, err| {
        this.child(div().px_3().py_1().text_sm().text_color(danger).child(err))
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
    let per_page = self.view.pagination.per_page;
    let elapsed = self.view.data.elapsed_ms;
    let loading = self.view.loading;

    // 行数信息说人话：不做数学题的 `0–100 / 100` 看不出是「第几行」还是「几页」。
    let range = if total == 0 {
      "共 0 行".to_string()
    } else {
      format!("第 {}–{} 行 · 共 {total} 行", start + 1, end)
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
      // 只有一页时不显示翻页器：两个永远点不动的箭头只是噪音。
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
          .child(div().text_xs().text_color(muted).child("每页"))
          .children([100usize, 500, 1000].map(|n| {
            // 当前档位必须有选中态，否则三个按钮看起来一模一样。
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
          .child(format!("耗时 {elapsed} ms")),
      )
      .child(
        Button::new("toggle-beautify")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Sigma))
          .tooltip(if self.view.beautify {
            "浮点精度：已按设置截断"
          } else {
            "浮点精度：显示原始值"
          })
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
      // SQL：旧版是 hover card 里展示，这里改为按钮弹出只读编辑器，
      // 顺手解决了「SQL 太长时 hover card 被截断」的老问题。
      .child(
        Button::new("show-sql")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Code))
          .tooltip("查看 SQL")
          .disabled(self.view.data.sql.is_none())
          .on_click(cx.listener(|this, _, window, cx| this.open_sql_dialog(window, cx))),
      )
      .child(
        Button::new("export")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Download))
          .tooltip("导出")
          .on_click(cx.listener(|this, _, window, cx| this.open_export_dialog(window, cx))),
      )
      .when(loading, |this| {
        this.child(div().text_xs().text_color(muted).child("查询中…"))
      })
  }

  /// 打开「查看 SQL」对话框。
  ///
  /// 用 `WindowExt::open_dialog` 而非新建窗口：内容是一次性展示，不需要
  /// 独立生命周期。builder 是 `Fn`（对话框重绘时可能再跑），因此里面只能
  /// 借用捕获值，真正要 move 进子闭包的东西必须每帧重新 clone。
  fn open_sql_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    use gpui_kit::component::WindowExt as _;

    let Some(sql) = self.view.data.sql.clone() else {
      return;
    };
    let text: SharedString = sql.into();

    window.open_dialog(cx, move |dialog, _, _| {
      let content_text = text.clone();
      let copy_text = text.clone();
      dialog
        .title("SQL")
        .w(px(720.))
        .content(move |content, _, cx| {
          content.child(
            div()
              .w_full()
              .max_h(px(420.))
              .overflow_hidden()
              .p_3()
              .rounded(cx.theme().radius)
              .bg(cx.theme().muted)
              .font_family(cx.theme().mono_font_family.clone())
              .text_sm()
              .child(content_text.clone()),
          )
        })
        .footer(
          gpui_kit::component::h_flex()
            .gap_2()
            .justify_end()
            .w_full()
            .child(
              Button::new("copy-sql")
                .small()
                .label("复制")
                .on_click(move |_, _, cx| {
                  cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copy_text.to_string()));
                }),
            ),
        )
    });
  }

  /// 打开导出对话框（P2-4）。
  ///
  /// 迁移前是 `ExportFileDialog.tsx`（react-hook-form + zod）。这里用 Kit 的
  /// `Dialog` + `InputState` / `TextareaState` / `SelectState`：表单校验退化
  /// 成「点确定时逐项检查」，不需要额外框架（§8.4 的建议做法）。
  ///
  /// 关键点（见 `WindowExt::open_dialog` 的文档）：**实体必须在打开前创建**。
  /// 在 builder 里 `cx.new` 会让每次重绘都换一个 `InputState`，用户的输入会丢。
  /// 所以下面先建好状态，再把它 move 进闭包。
  fn open_export_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    use app_service::{ExportFormat, SEPARATORS};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::input::TextareaState;
    use gpui_kit::component::notification::Notification;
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

    let path_input = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder("导出文件路径，例如 C:/tmp/out.csv")
        .default_value(suggested)
    });
    let sql_input = cx.new(|cx| {
      TextareaState::new(window, cx)
        .placeholder("留空则使用当前结果的 SQL")
        .rows(6)
        .default_value(initial_sql.clone())
    });
    let format_select = cx.new(|cx| {
      let items = SearchableVec::new(
        [ExportFormat::Csv, ExportFormat::Parquet, ExportFormat::Xlsx]
          .into_iter()
          .map(|format| format.as_str().to_string())
          .collect::<Vec<_>>(),
      );
      SelectState::new(items, None, window, cx)
    });
    let separator_select = cx.new(|cx| {
      let items = SearchableVec::new(
        SEPARATORS
          .iter()
          .map(|(value, label)| format!("{value}\u{1}{label}"))
          .collect::<Vec<_>>(),
      );
      SelectState::new(items, None, window, cx)
    });

    // 一次性焦点：只在第一次构建时聚焦路径输入框。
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

      // 每帧为内容与按钮准备独立的句柄副本：builder 是 `Fn`，不能把捕获值
      // move 出去；实体句柄是廉价的 `Entity` clone。
      let (p, s, f, sep) = (
        path_input.clone(),
        sql_input.clone(),
        format_select.clone(),
        separator_select.clone(),
      );

      dialog
        .title("导出数据")
        .w(px(680.))
        .content(move |content, _, cx| {
          let muted = cx.theme().muted_foreground;
          content
            .child(
              gpui_kit::component::v_flex()
                .gap_2()
                .w_full()
                .child(field_label("文件路径", muted))
                .child(Input::new(&p)),
            )
            .child(
              gpui_kit::component::v_flex()
                .gap_2()
                .w_full()
                .child(field_label("SQL（可选，留空用当前结果）", muted))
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
                    .child(field_label("格式", muted))
                    .child(Select::new(&f).w_full()),
                )
                .child(
                  gpui_kit::component::v_flex()
                    .flex_1()
                    .gap_2()
                    .child(field_label("分隔符（CSV）", muted))
                    .child(Select::new(&sep).w_full()),
                ),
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
                .label("取消")
                .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
              Button::new("export-ok")
                .small()
                .primary()
                .label("导出")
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
                      window.push_notification(Notification::error("文件路径不能为空"), cx);
                      return;
                    }
                    let sql = match s.read(cx).value().to_string() {
                      text if text.trim().is_empty() => fallback_sql.clone(),
                      text => text,
                    };
                    if sql.trim().is_empty() {
                      window.push_notification(Notification::error("没有可导出的 SQL"), cx);
                      return;
                    }
                    let format = f.read(cx).selected_value().cloned();
                    let separator = sep
                      .read(cx)
                      .selected_value()
                      .map(|value: &String| value.split('\u{1}').next().unwrap_or("").to_string());

                    let Some(payload) = payload.clone() else {
                      window.push_notification(Notification::error("没有可用的数据源"), cx);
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
                          format!("已导出 {}（{} ms）", summary.path, summary.elapsed_ms),
                          cx,
                        ),
                        Err(err) => state.set_status(format!("导出失败: {err}"), cx),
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

fn field_label(text: &'static str, color: gpui_kit::Hsla) -> impl IntoElement {
  div().text_xs().text_color(color).child(text)
}

/// 用显示名做默认文件名：去掉路径分隔符与 Windows 非法字符。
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

/// `csv` / `parquet` / `xlsx` 路径要包成表函数，否则 SQL 会把路径当标识符。
///
/// 与 [`TableViewState::table_expression`] 同一规则，抽出来是为了让
/// `refresh` 的闭包不依赖 `&self`。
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
