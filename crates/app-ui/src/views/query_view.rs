//! Query view (P2-3): SQL editor + execution toolbar + result subtabs.
//!
//! Replaces the old `pages/editor/index.tsx` + `EditorToolbar.tsx` + `QueryTabs.tsx` +
//! `components/views/QueryView.tsx`:
//!
//! ```text
//! +--------------------------------------------------+
//! | Run · Run in new tab · limit · Format · source   | <- toolbar
//! +--------------------------------------------------+
//! | SQL editor (EditorState + tree-sitter-sql)       |
//! +--------------------------------------------------+
//! | Result 1 | Result 2 | ...                        | <- subtabs
//! | Result grid (reuses TableView)                   |
//! +--------------------------------------------------+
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
use crate::state::{AppState, NoticeLevel, QueryResultTab};
use crate::table_data::TableViewState;
use crate::views::table_view::{TableView, TableViewEvent};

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
      let view = cx.new(|cx| TableView::new(app, state, window, cx));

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

      self.results.push((result_id.clone(), view));
    }

    let Some((_, view)) = self.results.iter().find(|(id, _)| id == &result_id) else {
      self.running = false;
      return;
    };
    view.update(cx, |view, cx| view.set_query(&sql, self.has_limit, cx));
  }

  /// Show the error under the grid and record it in the notification centre.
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
        // starts at 240px (same look as before), result area keeps at least 160px (toolbar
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
          .tooltip("运行(Ctrl-Enter)")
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
            "当前: limit 分页"
          } else {
            "当前: 不分页"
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

/// Shared helper for building completion metadata in `AppState` (avoids repeating field access).
pub fn completion_meta(app: &AppState, db_id: &str) -> SqlCompletion {
  app.completion_for(db_id)
}
