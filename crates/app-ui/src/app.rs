//! 根视图（P1-3 / P2-6）：ASide + Sidebar + 标签栏 + Content + StatusBar。
//!
//! 对应迁移前 `Home.tsx` + `Layout.tsx` + `sidebar/index.tsx` +
//! `components/PageTabs.tsx` 的骨架：
//!
//! ```text
//! ┌────┬───────────────────┬──────────────────────────────┐
//! │ 36 │ Sidebar（数据源树）│ TabBar：表 / 查询标签          │
//! │    │                   ├──────────────────────────────┤
//! │    │                   │ Content（当前标签的视图）      │
//! └────┴───────────────────┴──────────────────────────────┘
//! │ StatusBar：数据源 / 行数 / 耗时 / 主题                    │
//! ```
//!
//! **标签内容的分派**：`tabs.tabs` 是唯一的事实来源（顺序、激活项、查询文本
//! 都在里面），这里只维护 `tab id -> Entity` 的映射。这样关闭标签、重排标签
//! 都只需要改 `TabManager`，视图实体按需创建、随标签一起丢弃。

use std::collections::HashMap;
use std::sync::Arc;

use app_service::dialect::DialectPayload;
use app_service::settings::ThemePreference;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
  PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
  Subscription, Window, div, px,
};

use crate::dialogs::load_csv::{LoadCsvDialog, open_load_csv};
use crate::state::{AppState, SchemaMap, TabKind};
use crate::theme;
use crate::tree_data::{DbNode, DbTree, NodeKind};
use crate::views::database_tree::{DbTreeView, TreeRequest};
use crate::views::query_view::QueryView;
use crate::views::table_view::TableView;

/// 标签页的内容视图。
///
/// 两种视图的实体类型不同，`AnyView` 让它们能放进同一个映射；具体类型的
/// 操作在创建时就完成（见 `open_node` / `open_query_tab`），渲染期只 clone。
#[derive(Clone)]
enum TabView {
  Table(Entity<TableView>),
  Query(Entity<QueryView>),
}

impl TabView {
  fn into_any(self) -> gpui_kit::AnyView {
    match self {
      Self::Table(view) => view.into(),
      Self::Query(view) => view.into(),
    }
  }
}

/// 标签拖拽的载荷（P2-6）。
///
/// 只带 id 和标签文案：源下标在拖拽开始时可能已经过期（拖拽期间用户
/// 仍可触发「新建查询」），落点也用不到它——重排请求只关心「拖到哪个
/// 位置」，位置由接收方决定。
#[derive(Clone)]
struct TabDrag {
  id: String,
  label: SharedString,
}

/// 跟随指针的拖拽浮层。
struct TabDragPreview {
  label: SharedString,
}

impl Render for TabDragPreview {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    div()
      .px_2()
      .py_1()
      .text_xs()
      .rounded(cx.theme().radius)
      .border_1()
      .border_color(cx.theme().drag_border)
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .shadow_sm()
      .child(self.label.clone())
  }
}

/// 根视图。
pub struct AppRoot {
  app: Entity<AppState>,
  tree: Entity<DbTreeView>,
  /// 标签 id → 视图实体。
  views: HashMap<String, TabView>,
  /// CSV 导入对话框的状态。持久存在，关掉再打开保留上次填写内容。
  load_csv: Entity<LoadCsvDialog>,
  /// `AppState` 的可观察订阅。持有它是为了让状态栏随状态变化重绘；
  /// drop 掉订阅就失效了，所以即使不直接读取也要保留字段。
  _status: Subscription,
}

impl AppRoot {
  pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let app = cx.new(AppState::new);

    // 已保存的主题偏好在启动时应用一次。
    let preference = app.read(cx).settings.theme;
    theme::apply(preference, Some(window), cx);

    let tree = cx.new(|cx| DbTreeView::new(app.clone(), window, cx));

    // 树的交互接回根视图：打开节点 → 新建标签页并查询。
    let weak = cx.entity().downgrade();
    tree.update(cx, |tree, _| {
      tree.set_sink(std::rc::Rc::new(move |request, window, cx| {
        if let Some(root) = weak.upgrade() {
          root.update(cx, |root, cx| match request {
            TreeRequest::Open { node } => root.open_node(&node, window, cx),
            TreeRequest::OpenPath(path) => {
              if let Some(node) = root.tree.read(cx).find_node(&path).cloned() {
                root.open_node(&node, window, cx);
              }
            }
            TreeRequest::CopyPath(path) => {
              cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path));
            }
            TreeRequest::NewQuery { db_id } => root.open_query_tab(&db_id, "", window, cx),
            TreeRequest::LoadCsv => root.open_load_csv(window, cx),
          });
        }
      }));
    });

    let load_csv = cx.new(|cx| LoadCsvDialog::new(window, cx));

    // 状态栏跟随 AppState 变化刷新。
    let status = cx.observe(&app, |_, _, cx| cx.notify());

    Self {
      app,
      tree,
      views: HashMap::new(),
      load_csv,
      _status: status,
    }
  }

  /// 打开「导入 CSV」对话框（P2-5）。
  ///
  /// 导入成功后会拿到新的 `.duckdb` 路径，直接复用 `open_payload`：
  /// 结构树、列元数据、补全素材一次到位，不需要专门的「刷新」路径。
  pub fn open_load_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let service = self.app.read(cx).service.clone();
    let this = cx.entity().downgrade();
    let dialog = self.load_csv.clone();

    open_load_csv(dialog, service, window, cx, move |path, cx| {
      if let Some(root) = this.upgrade() {
        root.update(cx, |root, cx| root.open_duckdb(path, cx));
      }
    });
  }

  // ------------------------------------------------------------ 打开数据源

  /// 打开 `.duckdb` 文件。路径由调用方给出（P4 才接系统文件对话框）。
  pub fn open_duckdb(&mut self, path: impl Into<String>, cx: &mut Context<Self>) {
    self.open_payload(DialectPayload::duckdb(path), cx);
  }

  /// 打开文件夹。
  pub fn open_folder(&mut self, path: impl Into<String>, cx: &mut Context<Self>) {
    self.open_payload(DialectPayload::folder(path), cx);
  }

  /// 打开单个文件（csv / parquet / xlsx）。
  pub fn open_file(&mut self, path: impl Into<String>, cx: &mut Context<Self>) {
    self.open_payload(DialectPayload::file(path), cx);
  }

  /// 弹出系统的「打开文件」对话框。
  ///
  /// §5.1 提醒 `blocking_*` 在 GPUI 主线程会死锁，所以走 `prompt_for_paths`
  /// 的 oneshot 通道，在后台等待结果。
  pub fn pick_source(&mut self, folders: bool, _window: &mut Window, cx: &mut Context<Self>) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
      files: !folders,
      directories: folders,
      multiple: false,
      prompt: Some(if folders {
        "选择数据文件夹".into()
      } else {
        "选择 .duckdb / .parquet / .csv 文件".into()
      }),
    });

    let this = cx.entity().downgrade();
    cx.spawn(async move |_this, cx| {
      let result = receiver.await;
      let Ok(Ok(Some(paths))) = result else {
        return;
      };
      let Some(path) = paths.into_iter().next() else {
        return;
      };
      let path = path.to_string_lossy().to_string();

      let _ = this.update(cx, |root, cx| {
        if folders || std::path::Path::new(&path).is_dir() {
          root.open_folder(path, cx);
        } else if path.to_lowercase().ends_with(".duckdb") {
          root.open_duckdb(path, cx);
        } else {
          root.open_file(path, cx);
        }
      });
    })
    .detach();
  }

  fn open_payload(&mut self, payload: DialectPayload, cx: &mut Context<Self>) {
    let db_id = self
      .app
      .update(cx, |state, cx| state.open_source(payload.clone(), cx));

    self.app.update(cx, |state, cx| {
      state.set_status(
        format!(
          "正在读取 {} 的结构…",
          payload.path.clone().unwrap_or_default()
        ),
        cx,
      );
    });

    let service = self.app.read(cx).service.clone();
    let tree = self.tree.clone();
    let payload_for_meta = payload.clone();

    cx.spawn(async move |this, cx| {
      let payload_for_tree = payload_for_meta.clone();
      // 结构树和列元数据一起取：`get_db` 只给表名，补全需要列名与类型。
      // 两次调用都在同一个后台任务里串行，避免出现「树有了、补全还是空」
      // 的中间态。
      let result = cx
        .background_executor()
        .spawn(async move {
          pollster::block_on(async {
            let node = service.get_db(&payload_for_tree).await?;
            let columns = service.all_columns(&payload_for_tree).await?;
            Ok::<_, app_service::ServiceError>((node, columns))
          })
        })
        .await;

      let _ = this.update(cx, |root, cx| match result {
        Ok((node, columns)) => {
          let tree_data = DbTree::from_tree_node(&node);
          let count = count_tables(&tree_data);
          let (schema_map, default_database) = app_service::schema_index(&columns);
          tree.update(cx, |tree, cx| tree.load(&db_id, tree_data, cx));
          root.app.update(cx, |state, cx| {
            state.db_list.set_schema_map(
              &db_id,
              to_schema_map(schema_map),
              default_database.clone(),
            );
            state.set_status(format!("已打开 · {count} 张表"), cx);
          });
        }
        Err(err) => {
          root.app.update(cx, |state, cx| {
            state.set_status(format!("打开失败: {err}"), cx);
          });
        }
      });
    })
    .detach();
  }

  // ---------------------------------------------------------------- 标签页

  fn open_node(&mut self, node: &DbNode, window: &mut Window, cx: &mut Context<Self>) {
    if matches!(
      node.kind,
      NodeKind::Column | NodeKind::Database | NodeKind::Root | NodeKind::Folder
    ) {
      return;
    }

    let Some(db_id) = self.tree.read(cx).db_id().map(str::to_string) else {
      return;
    };

    // 旧版对 schema 节点打开的是 information_schema 表格视图；
    // P1 直接按 `schema.` 前缀查树下的表，避免为一个视图再写一条命令。
    let (target, display) = match node.kind {
      NodeKind::Schema => (format!("{}.*", node.id), format!("{} （结构）", node.name)),
      _ => (node.id.clone(), node.name.clone()),
    };

    let app = self.app.clone();
    let tab_id = app.update(cx, |state, cx| {
      let id = state.tabs.open_table(&db_id, &target, None, &display);
      cx.notify();
      id
    });

    if self.views.contains_key(&tab_id) {
      cx.notify();
      return;
    }

    let view_state = crate::table_data::TableViewState::new_table(&db_id, &target, None, &display);
    let entity = cx.new(|cx| TableView::new(app, view_state, window, cx));
    entity.update(cx, |view, cx| view.refresh(cx));

    self.views.insert(tab_id, TabView::Table(entity));
    cx.notify();
  }

  /// 新建查询标签（`Ctrl-N` / 侧栏按钮 / 右键菜单）。
  pub fn open_query_tab(
    &mut self,
    db_id: &str,
    sql: &str,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let db_id = if db_id.is_empty() {
      match self.app.read(cx).db_list.active_id.clone() {
        Some(id) => id,
        None => {
          self
            .app
            .update(cx, |state, cx| state.set_status("先打开一个数据源", cx));
          return;
        }
      }
    } else {
      db_id.to_string()
    };

    let app = self.app.clone();
    let tab_id = app.update(cx, |state, cx| {
      let id = state.tabs.open_query(&db_id, sql);
      cx.notify();
      id
    });

    let entity = cx.new(|cx| QueryView::new(app, tab_id.clone(), window, cx));
    self.views.insert(tab_id, TabView::Query(entity));
    cx.notify();
  }

  /// 关闭标签。当前标签被关掉时按「左邻居优先」激活下一个。
  pub fn close_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
    self.views.remove(tab_id);
    self.app.update(cx, |state, cx| {
      state.tabs.close(tab_id);
      cx.notify();
    });
    cx.notify();
  }

  fn select_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
    self.app.update(cx, |state, cx| {
      state.tabs.active_id = Some(tab_id.to_string());
      cx.notify();
    });
    cx.notify();
  }

  /// 重排标签（拖拽或右键「左移 / 右移」）。
  pub fn move_tab(&mut self, tab_id: &str, to: usize, cx: &mut Context<Self>) {
    let changed = self.app.update(cx, |state, cx| {
      let changed = state.tabs.move_tab(tab_id, to);
      if changed {
        cx.notify();
      }
      changed
    });
    if changed {
      cx.notify();
    }
  }

  fn active_view(&self, cx: &App) -> Option<TabView> {
    let active_id = self.app.read(cx).tabs.active_id.clone()?;
    self.views.get(&active_id).cloned()
  }

  /// 供其它模块（以及测试）检查已打开的标签。
  pub fn tab_count(&self) -> usize {
    self.views.len()
  }

  // ---------------------------------------------------------------- 主题

  fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let next = match self.app.read(cx).settings.theme {
      ThemePreference::System => ThemePreference::Light,
      ThemePreference::Light => ThemePreference::Dark,
      ThemePreference::Dark => ThemePreference::System,
    };

    self.app.update(cx, |state, cx| {
      state.settings.theme = next;
      let settings = state.settings.clone();
      if let Err(err) = state.settings_service.save(&settings) {
        log::warn!("保存主题失败: {err}");
      }
      cx.notify();
    });

    theme::apply(next, Some(window), cx);
  }

  fn theme_label(&self, cx: &App) -> &'static str {
    match self.app.read(cx).settings.theme {
      ThemePreference::System => "跟随系统",
      ThemePreference::Light => "浅色",
      ThemePreference::Dark => "深色",
    }
  }
}

impl Render for AppRoot {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let active = self.active_view(cx);
    let status = self.app.read(cx).status.clone();
    let tabs = self.app.read(cx).tabs.tabs.clone();
    let active_id = self.app.read(cx).tabs.active_id.clone();
    let db_name = self
      .app
      .read(cx)
      .db_list
      .active()
      .map(|entry| entry.display_name.clone())
      .unwrap_or_else(|| "未打开数据源".into());

    gpui_kit::component::v_flex()
      .id("app-root")
      .size_full()
      .min_h_0()
      // 全局动作：Ctrl-N 新建查询、Ctrl-W 关闭当前标签。
      //
      // `.id()` 是必需的：`on_action` 属于 `InteractiveElement`，只有
      // `Stateful` 元素才提供。没有 id 的 `Div` 只实现样式与层叠。
      //
      // 绑在根视图上而不是 `cx.bind_keys` 的全局 scope：`Ctrl-W` 在很多
      // 输入框里有「删除前一个词」的默认绑定（Kit 的 Input 用
      // `alt-backspace`/`ctrl-backspace`，此处不冲突），但把标签级动作
      // 限定在应用根上更安全——将来接入编辑器时不会和编辑器自己的键冲突。
      .on_action(
        cx.listener(|this: &mut AppRoot, _: &crate::NewQuery, window, cx| {
          this.open_query_tab("", "", window, cx);
        }),
      )
      .on_action(
        cx.listener(|this: &mut AppRoot, _: &crate::CloseTab, _, cx| {
          if let Some(id) = this.app.read(cx).tabs.active_id.clone() {
            this.close_tab(&id, cx);
          }
        }),
      )
      .child(
        gpui_kit::component::h_flex()
          .flex_1()
          .min_h_0()
          .w_full()
          // ASide：36px 图标列，替代旧版侧栏顶部的折叠按钮组。
          .child(
            // 用 `justify_between` 分两组，而不是 `flex_1` 占位：
            // 占位块在没有确定高度的父容器里会把底部按钮顶出可视区。
            gpui_kit::component::v_flex()
              .w(px(36.))
              .h_full()
              .items_center()
              .justify_between()
              .py_2()
              .border_r_1()
              .border_color(border)
              .child(
                gpui_kit::component::v_flex()
                  .items_center()
                  .gap_1()
                  .child(
                    Button::new("open-file")
                      .ghost()
                      .small()
                      .icon(Icon::new(IconName::FolderOpen))
                      .tooltip("打开文件")
                      .on_click(
                        cx.listener(|this, _, window, cx| this.pick_source(false, window, cx)),
                      ),
                  )
                  .child(
                    Button::new("open-folder")
                      .ghost()
                      .small()
                      .icon(Icon::new(IconName::Folder))
                      .tooltip("打开文件夹")
                      .on_click(
                        cx.listener(|this, _, window, cx| this.pick_source(true, window, cx)),
                      ),
                  )
                  .child(
                    Button::new("new-query")
                      .ghost()
                      .small()
                      .icon(Icon::new(IconName::SquareTerminal))
                      .tooltip("新建查询（Ctrl-N）")
                      .on_click(
                        cx.listener(|this, _, window, cx| this.open_query_tab("", "", window, cx)),
                      ),
                  )
                  .child(
                    Button::new("load-csv")
                      .ghost()
                      .small()
                      .icon(Icon::new(IconName::FileSpreadsheet))
                      .tooltip("导入 CSV")
                      .on_click(cx.listener(|this, _, window, cx| this.open_load_csv(window, cx))),
                  ),
              )
              .child(
                Button::new("theme")
                  .ghost()
                  .small()
                  .icon(Icon::new(IconName::SunMoon))
                  .tooltip("切换主题")
                  .on_click(cx.listener(|this, _, window, cx| this.cycle_theme(window, cx))),
              ),
          )
          // Sidebar：数据源树。
          .child(
            div()
              .w(px(260.))
              .h_full()
              .border_r_1()
              .border_color(border)
              .child(self.tree.clone()),
          )
          // Content：标签栏 + 当前视图。
          .child(
            gpui_kit::component::v_flex()
              .flex_1()
              .min_w_0()
              .h_full()
              .child(self.render_tab_bar(&tabs, active_id.as_deref(), muted, cx))
              .child(
                div()
                  .flex_1()
                  .min_h_0()
                  .w_full()
                  .when_some(active, |this, view| this.child(view.into_any()))
                  .when(tabs.is_empty(), |this| {
                    this.child(self.render_empty_state(muted))
                  }),
              ),
          ),
      )
      .child(
        StatusBar::new()
          .left(div().text_xs().child(SharedString::from(db_name)))
          .left(div().text_xs().child(" · "))
          .left(div().text_xs().child(SharedString::from(status)))
          .right(
            Button::new("status-theme")
              .ghost()
              .xsmall()
              .label(self.theme_label(cx))
              .on_click(cx.listener(|this, _, window, cx| this.cycle_theme(window, cx))),
          ),
      )
  }
}

impl AppRoot {
  fn render_tab_bar(
    &self,
    tabs: &[crate::state::Tab],
    active_id: Option<&str>,
    muted: gpui_kit::Hsla,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let border = cx.theme().border;
    if tabs.is_empty() {
      return div()
        .h(px(34.))
        .border_b_1()
        .border_color(border)
        .into_any_element();
    }

    let selected = active_id
      .and_then(|id| tabs.iter().position(|tab| tab.id == id))
      .unwrap_or(0);

    let items = tabs.iter().map(|tab| {
      // 图标区分表 / 查询，与旧版 `tabTypeIcon` 一致。
      let icon = match tab.kind {
        TabKind::Query => IconName::SquareTerminal,
        _ => IconName::Table2,
      };

      let item = Tab::new()
        .label(SharedString::from(tab.display_name.clone()))
        .icon(Icon::new(icon).xsmall())
        .small();

      let id = tab.id.clone();
      let drag_id = tab.id.clone();
      let drag_label: SharedString = tab.display_name.clone().into();
      let drop_id = tab.id.clone();
      item
        .on_click(cx.listener(move |this, _, _, cx| this.select_tab(&id, cx)))
        // 拖拽重排（§P2-6）：`Tab` 实现了 `InteractiveElement`，可以直接挂
        // `on_drag` / `on_drop`。`TabBar` 自己会覆盖 `on_click`，但拖拽走的是
        // 鼠标移动路径，两者互不干扰。
        .on_drag(
          TabDrag {
            id: drag_id,
            label: drag_label.clone(),
          },
          |drag: &TabDrag, _, _, cx| {
            cx.new(|_| TabDragPreview {
              label: drag.label.clone(),
            })
          },
        )
        // 拖到某个标签上：占据它的位置（等价于把源标签插到该下标）。
        // `move_tab` 内部是「先删后插」，因此插入下标就是最终下标，
        // 无论源在目标左侧还是右侧都成立。
        .drag_over::<TabDrag>(|style, _, _, cx| {
          style.bg(cx.theme().drop_target).rounded(cx.theme().radius)
        })
        .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
          let tabs = &this.app.read(cx).tabs.tabs;
          let Some(target) = tabs.iter().position(|tab| tab.id == drop_id) else {
            return;
          };
          if tabs.iter().all(|tab| tab.id != drag.id) {
            return;
          }
          this.move_tab(&drag.id, target, cx);
          this.select_tab(&drag.id, cx);
        }))
        .suffix(
          Button::new(SharedString::from(format!("close-{}", tab.id)))
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::X))
            .tooltip("关闭（Ctrl-W）")
            .on_click(cx.listener({
              let id = tab.id.clone();
              move |this, _, _, cx| this.close_tab(&id, cx)
            })),
        )
    });

    div()
      .h(px(34.))
      .flex_shrink_0()
      .w_full()
      .flex()
      .items_center()
      .border_b_1()
      .border_color(border)
      .px_1()
      .child(
        // `TabBar` 自身不设宽度上限，交给它 `flex_1` 吃掉除尾部占位区以外
        // 的空间；标签溢出时它内部横向滚动。
        div().flex_1().min_w_0().h_full().child(
          TabBar::new("main-tabs")
            .small()
            .selected_index(selected)
            .children(items)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
              let tabs: Vec<String> = this
                .app
                .read(cx)
                .tabs
                .tabs
                .iter()
                .map(|tab| tab.id.clone())
                .collect();
              if let Some(id) = tabs.get(*index) {
                this.select_tab(id, cx);
              }
            })),
        ),
      )
      // 「拖到末尾」的落点。
      //
      // 这里刻意**不用** `TabBar::last_empty_space`：它只在 `suffix` 或
      // `menu` 存在时才被渲染（`tab_bar.rs` 里 `has_suffix_or_menu` 的
      // `then`），我们两者都没设，放进去的落点会被静默丢弃。柱子外侧
      // 一个真实的占位块既能让拖动有地方落，也让「末尾」在视觉上留白。
      .child(
        div()
          .id("tab-bar-tail")
          .flex_1()
          .min_w(px(24.))
          .h_full()
          .drag_over::<TabDrag>(|style, _, _, cx| style.bg(cx.theme().drop_target))
          .on_drop(cx.listener(|this, drag: &TabDrag, _, cx| {
            let last = this.app.read(cx).tabs.tabs.len().saturating_sub(1);
            this.move_tab(&drag.id, last, cx);
            this.select_tab(&drag.id, cx);
          })),
      )
      .when(tabs.is_empty(), |this| {
        this.child(div().text_xs().text_color(muted))
      })
      .into_any_element()
  }

  fn render_empty_state(&self, muted: gpui_kit::Hsla) -> impl IntoElement {
    gpui_kit::component::v_flex()
      .size_full()
      .items_center()
      .justify_center()
      .gap_2()
      .text_color(muted)
      .child(Icon::new(IconName::Database).small())
      .child(div().text_sm().child("打开一个 .duckdb 或文件夹开始浏览"))
      .child(
        div()
          .text_xs()
          .child("Ctrl-N 新建查询 · Ctrl-Shift-O 打开文件夹"),
      )
  }
}

/// `app-service` 的索引类型与 UI 的类型是同一个（`BTreeMap<String, ...>`），
/// 这里只做一次显式转换，避免两边定义漂移时静默通过。
fn to_schema_map(index: app_service::SchemaIndex) -> SchemaMap {
  index
}

fn count_tables(tree: &DbTree) -> usize {
  fn walk(nodes: &[DbNode]) -> usize {
    nodes
      .iter()
      .map(|node| match node.kind {
        NodeKind::Table | NodeKind::View | NodeKind::File(_) => 1 + walk(&node.children),
        _ => walk(&node.children),
      })
      .sum()
  }
  walk(&tree.roots)
}

/// `Arc` 引入仅为保持与 `AppState` 的字段类型一致；此处显式标注避免告警。
const _: Option<Arc<AppState>> = None;
