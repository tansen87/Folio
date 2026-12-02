//! 查询视图（P2-3）：SQL 编辑器 + 执行工具栏 + 结果子标签。
//!
//! 替代旧版 `pages/editor/index.tsx` + `EditorToolbar.tsx` + `QueryTabs.tsx` +
//! `components/views/QueryView.tsx` 四者的组合：
//!
//! ```text
//! ┌───────────────────────────────────────────────────┐
//! │ 运行 · 在新标签运行 · limit 开关 · 格式化 · 数据源  │ ← 工具栏
//! ├───────────────────────────────────────────────────┤
//! │ SQL 编辑器（EditorState + tree-sitter-sql）        │
//! ├───────────────────────────────────────────────────┤
//! │ 结果 1 │ 结果 2 │ …                               │ ← 子标签
//! │ 结果表格（复用 TableView）                          │
//! └───────────────────────────────────────────────────┘
//! ```
//!
//! 三个与旧版一致的行为：
//!
//! 1. 有选区时只执行选区，否则执行全文（旧版 `getStmt`）。
//! 2. `limit` 开启时用 `paging_query`（带总行数），关闭时用 `query`。
//! 3. 执行结果落在当前子标签里；「在新标签运行」总是追加一个子标签。
//!
//! 与旧版的差异：SQL 文本存在 `Tab.sql` 里而不是全局 `docs` map。旧版把
//! 编辑器内容与「查询结果」拆在两个 store（`docsAtom` / `subTabsAtomFamily`），
//! 关标签时要手动清 `docs`，漏清就泄漏；现在跟着标签一起释放。

use std::rc::Rc;

use app_service::sql_completion::SqlCompletion;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
  Pixels, Render, SharedString, Styled as _, Window, div, px,
};

use crate::components::sql_editor::SqlEditor;
use crate::state::{AppState, QueryResultTab};
use crate::table_data::TableViewState;
use crate::views::table_view::{TableView, TableViewEvent};

/// 查询视图。一个查询标签对应一个 [`QueryView`]。
pub struct QueryView {
  app: Entity<AppState>,
  tab_id: String,
  editor: Entity<SqlEditor>,
  /// 子标签 id → 结果视图。与 `Tab.results` 一一对应，顺序由后者决定。
  results: Vec<(String, Entity<TableView>)>,
  /// 当前激活的子标签。
  active_result: Option<String>,
  /// 工具栏的 limit 开关（旧版 `hasLimit`，默认开）。
  has_limit: bool,
  /// 正在执行：防止连点重复提交。
  running: bool,
  error: Option<String>,
}

impl QueryView {
  pub fn new(
    app: Entity<AppState>,
    tab_id: impl Into<String>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let tab_id = tab_id.into();
    let (db_id, sql, has_limit) = {
      let state = app.read(cx);
      let tab = state.tabs.tab(&tab_id);
      (
        tab.map(|tab| tab.db_id.clone()).unwrap_or_default(),
        tab.map(|tab| tab.sql.clone()).unwrap_or_default(),
        true,
      )
    };

    // 补全素材按「当前标签的数据源」实时读取：用户可能在另一个标签里
    // 重新打开了同名库，元数据会变。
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

    Self {
      app,
      tab_id,
      editor,
      results: Vec::new(),
      active_result: None,
      has_limit,
      running: false,
      error: None,
    }
  }

  pub fn tab_id(&self) -> &str {
    &self.tab_id
  }

  /// 执行 SQL。
  ///
  /// `new_tab = true` 对应工具栏的「在新标签运行」：无论当前是否有结果，
  /// 都追加一个子标签；否则覆盖当前子标签（没有则新建第一个）。
  pub fn run(&mut self, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
    if self.running {
      return;
    }
    let Some(sql) = self.editor.read(cx).executable_sql(cx) else {
      self.error = Some("没有可执行的 SQL".into());
      cx.notify();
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
    // 这里只需要确认数据源还在 `db_list` 里：真正的查询由结果视图发起，
    // 它自己会按 `db_id` 找到同一个 payload。
    if payload.is_none() {
      self.error = Some("没有可用的数据源".into());
      cx.notify();
      return;
    }

    // 结果子标签的增删走 `AppState`，这样重开标签时能恢复。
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
      self.error = Some("无法创建结果标签".into());
      cx.notify();
      return;
    };

    self.running = true;
    self.error = None;
    self.active_result = Some(result_id.clone());
    cx.notify();

    // 结果视图：已有则复用，没有就新建。
    if !self.results.iter().any(|(id, _)| id == &result_id) {
      let state = TableViewState::new_query(&db_id, &sql, self.has_limit, "结果");
      let app = self.app.clone();
      let view = cx.new(|cx| TableView::new(app, state, window, cx));

      // 结果视图的 loading 是查询完成的唯一可信信号（它自己管 query_seq）。
      // 由它驱动本视图的 `running` 与错误文案，不在外层再定时轮询。
      cx.subscribe(
        &view,
        |this: &mut Self, _, event: &TableViewEvent, cx| match event {
          TableViewEvent::Loaded { error, .. } => {
            this.running = false;
            this.error = error.clone();
            cx.notify();
          }
        },
      )
      .detach();

      self.results.push((result_id.clone(), view));
    }

    let Some((_, view)) = self.results.iter().find(|(id, _)| id == &result_id) else {
      self.running = false;
      return;
    };
    view.update(cx, |view, cx| view.set_query(&sql, self.has_limit, cx));
  }

  /// 格式化编辑器内容（旧版工具栏的「格式化」，走 `sqlformat`）。
  ///
  /// 与旧版一致：只重写编辑器文本，不自动执行。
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

  /// 切换查询绑定的数据源（旧版工具栏的 Session 下拉）。
  fn switch_database(&mut self, db_id: &str, cx: &mut Context<Self>) {
    let tab_id = self.tab_id.clone();
    let db_id = db_id.to_string();
    self.app.update(cx, |state, cx| {
      if let Some(tab) = state.tabs.tab_mut(&tab_id) {
        tab.db_id = db_id;
      }
      cx.notify();
    });
    // 补全素材来自 `AppState`，切换后编辑器下一次请求就会读到新的表结构；
    // 这里只清掉旧结果，避免用户误以为结果来自新库。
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
    let danger = cx.theme().danger;
    let active = self.active_view();
    let results: Vec<QueryResultTab> = self
      .app
      .read(cx)
      .tabs
      .tab(&self.tab_id)
      .map(|tab| tab.results.clone())
      .unwrap_or_default();

    gpui_kit::component::v_flex()
      .id(SharedString::from(format!("query-view-{}", self.tab_id)))
      .size_full()
      .min_h_0()
      // `Ctrl-Enter` 执行。
      //
      // 挂在查询视图根上即可，焦点在编辑器里也一样生效：Kit 虽然也在
      // `Input` 上下文把 `ctrl-enter` 绑定成 `Enter { secondary: true }`，
      // 但 `keymap` 会把**所有**匹配的绑定按上下文深度降序返回，`RunQuery`
      // 没有上下文谓词（深度 = 栈长，最深）因此先被派发并消费按键。
      // 见 `tests/ctrl_enter.rs`——那条测试实测的就是这个顺序，不要凭
      // 「更具体的绑定会覆盖」的直觉去改接线。
      .on_action(cx.listener(|this, _: &crate::RunQuery, window, cx| {
        this.run(false, window, cx);
      }))
      .on_action(cx.listener(|this, _: &crate::FormatSql, window, cx| {
        this.format_sql(window, cx);
      }))
      .child(self.render_toolbar(cx))
      .child(
        // 上：SQL 编辑器，下：结果区，中间是可拖拽的分割条。
        //
        // 旧版是 80/20 的 `ResizablePanelGroup`；迁移时为了省事写成固定
        // 240px，结果是「结果表永远只有半屏」。这里把分割条补回来：
        // 编辑器初始 240px（与旧观感一致），拖动范围 96px 起，结果区
        // 最少留 160px（约等于工具栏 + 表头 + 两行数据）。
        div().flex_1().min_h_0().w_full().child(
          gpui_kit::component::v_resizable(SharedString::from(format!(
            "query-split-{}",
            self.tab_id
          )))
          .child(
            gpui_kit::component::resizable_panel()
              .size(px(240.))
              .size_range(px(96.)..Pixels::MAX)
              .child(div().size_full().px_2().py_1().child(self.editor.clone())),
          )
          .child(
            gpui_kit::component::resizable_panel()
              .size_range(px(160.)..Pixels::MAX)
              .child(
                gpui_kit::component::v_flex()
                  .size_full()
                  .min_h_0()
                  .w_full()
                  .when_some(self.error.clone(), |this, err| {
                    this.child(div().px_3().py_1().text_sm().text_color(danger).child(err))
                  })
                  .child(self.render_result_tabs(&results, muted, cx))
                  .child(
                    div()
                      .flex_1()
                      .min_h_0()
                      .w_full()
                      .when_some(active, |this, view| this.child(view))
                      .when(results.is_empty(), |this| {
                        this.child(
                          gpui_kit::component::v_flex()
                            .size_full()
                            .items_center()
                            .justify_center()
                            .text_color(muted)
                            .text_sm()
                            .child("按 Ctrl-Enter 执行 SQL"),
                        )
                      }),
                  ),
              ),
          ),
        ),
      )
  }
}

impl QueryView {
  fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let db_name = self.current_db_name(cx);

    gpui_kit::component::h_flex()
      .h(px(38.))
      .flex_shrink_0()
      .w_full()
      .px_2()
      .gap_2()
      .items_center()
      .border_b_1()
      .border_color(border)
      .child(
        Button::new("run-query")
          .small()
          .primary()
          .icon(Icon::new(IconName::Play))
          .label("运行")
          .tooltip("运行（Ctrl-Enter）")
          .disabled(self.running)
          .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx))),
      )
      .child(
        Button::new("run-query-new")
          .small()
          .ghost()
          .icon(Icon::new(IconName::Plus))
          .tooltip("在新标签运行")
          .disabled(self.running)
          .on_click(cx.listener(|this, _, window, cx| this.run(true, window, cx))),
      )
      .child(
        Button::new("toggle-limit")
          .small()
          .ghost()
          .icon(Icon::new(if self.has_limit {
            IconName::Ban
          } else {
            IconName::CirclePlay
          }))
          .tooltip(if self.has_limit {
            "当前：limit 分页"
          } else {
            "当前：不分页"
          })
          .on_click(cx.listener(|this, _, _, cx| this.toggle_limit(cx))),
      )
      .child(
        Button::new("format-sql")
          .small()
          .ghost()
          .icon(Icon::new(IconName::WandSparkles))
          .tooltip("格式化 SQL")
          .on_click(cx.listener(|this, _, window, cx| this.format_sql(window, cx))),
      )
      .child(div().flex_1())
      .when(self.running, |this| {
        this.child(div().text_xs().text_color(muted).child("执行中…"))
      })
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
          .icon(Icon::new(IconName::Database))
          .label(db_name)
          .dropdown_caret(true)
          // 旧版是 DropdownMenu + Session 列表；这里用 Kit 的
          // `DropdownMenu` trait，菜单内容在打开时才构建，数据源列表
          // 每次都重新读，不会因为标签持有旧快照而失效。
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

  fn render_result_tabs(
    &self,
    results: &[QueryResultTab],
    muted: gpui_kit::Hsla,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    if results.is_empty() {
      return div().h(px(30.)).into_any_element();
    }

    let selected = self
      .active_result
      .as_ref()
      .and_then(|id| results.iter().position(|result| &result.id == id))
      .unwrap_or(0);

    let tabs = results.iter().map(|result| {
      let mut tab = Tab::new()
        .label(SharedString::from(result.display_name.clone()))
        .small();
      if !result.has_limit {
        tab = tab.icon(Icon::new(IconName::Infinity).xsmall());
      }
      let id = result.id.clone();
      tab
        .on_click(cx.listener(move |this, _, _, cx| {
          this.select_result(&id, cx);
        }))
        .suffix(
          Button::new(SharedString::from(format!("close-result-{}", result.id)))
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::X))
            .on_click(cx.listener({
              let id = result.id.clone();
              move |this, _, _, cx| this.close_result(&id, cx)
            })),
        )
    });

    div()
      .h(px(32.))
      .flex_shrink_0()
      .w_full()
      .px_1()
      .child(
        TabBar::new("query-result-tabs")
          .small()
          .selected_index(selected)
          .children(tabs),
      )
      .when(results.is_empty(), |this| {
        this.child(div().text_xs().text_color(muted))
      })
      .into_any_element()
  }
}

/// 供 `AppState` 构造补全素材时复用（避免每个调用点都写一遍字段访问）。
pub fn completion_meta(app: &AppState, db_id: &str) -> SqlCompletion {
  app.completion_for(db_id)
}
