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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use app_service::dialect::DialectPayload;
use app_service::settings::{SessionTab, SessionTabKind, ThemePreference};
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
use crate::tree_data::{DbNode, NodeKind};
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
  /// 恢复出来但还没取数的标签。启动时只查激活的那个，其余等用户点开——
  /// 否则一次启动会并发 N 条 SQL，窗口要等最慢的一条才「能用」。
  pending_refresh: HashSet<String>,
  /// `AppState` 的可观察订阅。持有它是为了让状态栏随状态变化重绘；
  /// drop 掉订阅就失效了，所以即使不直接读取也要保留字段。
  _status: Subscription,
  /// 退出 / 关窗时刷会话的订阅。同样必须持有，drop 即解除。
  _quit_guard: Subscription,
  _window_guard: Subscription,
}

impl AppRoot {
  pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let app = cx.new(AppState::new);

    // 已保存的主题偏好在启动时应用一次。
    let preference = app.read(cx).settings.theme;
    theme::apply(preference, Some(window), cx);

    let tree = cx.new(|cx| DbTreeView::new(app.clone(), window, cx));

    // 树的交互接回根视图。v2 的树同时装着所有数据源，所以每个请求都要带
    // db_id；根节点的点击（Activate）只切当前数据源，不重查库。
    let weak = cx.entity().downgrade();
    tree.update(cx, |tree, _| {
      tree.set_sink(std::rc::Rc::new(move |request, window, cx| {
        if let Some(root) = weak.upgrade() {
          root.update(cx, |root, cx| match request {
            TreeRequest::Activate { db_id } => root.activate_source(&db_id, cx),
            TreeRequest::Open { db_id, node } => {
              root.open_node(&db_id, &node, window, cx);
            }
            TreeRequest::OpenPath { db_id, path } => {
              if let Some(node) = root.tree.read(cx).find(&db_id, &path).cloned() {
                root.open_node(&db_id, &node, window, cx);
              }
            }
            TreeRequest::CopyPath(path) => {
              cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path));
            }
            TreeRequest::NewQuery { db_id } => root.open_query_tab(&db_id, "", window, cx),
            TreeRequest::CloseSource { db_id } => root.close_source(&db_id, cx),
            TreeRequest::OpenFile => root.pick_source(false, window, cx),
            TreeRequest::LoadCsv => root.open_load_csv(window, cx),
          });
        }
      }));
    });

    let load_csv = cx.new(|cx| LoadCsvDialog::new(window, cx));

    // 状态栏跟随 AppState 变化刷新。
    let status = cx.observe(&app, |_, _, cx| cx.notify());

    // 退出 / 关窗前补一次会话写入：标签里的 SQL 只在编辑时改内存，
    // 靠「事件驱动写盘」拿不到最后一次编辑。
    let quit_guard = cx.on_app_quit(|root, cx| {
      root.app.update(cx, |state, _| state.persist_session());
      async {}
    });

    let weak = cx.entity().downgrade();
    let window_guard = cx.on_window_closed(move |cx, _| {
      if let Some(root) = weak.upgrade() {
        root.update(cx, |root, cx| {
          root.app.update(cx, |state, _| state.persist_session());
        });
      }
    });

    let mut root = Self {
      app,
      tree,
      views: HashMap::new(),
      load_csv,
      pending_refresh: HashSet::new(),
      _status: status,
      _quit_guard: quit_guard,
      _window_guard: window_guard,
    };

    // 必须在 `views` / `tree` 都就位之后：恢复过程会建标签实体、加载结构树。
    root.restore_session(window, cx);
    root
  }

  // ------------------------------------------------------------ 会话恢复

  /// 恢复上次会话：重新打开数据源，再按原顺序重建标签。
  ///
  /// 失败处理原则：
  /// - 文件不在了 → 从会话里摘掉、静默跳过，不逐条弹「打开失败」；
  /// - 表被删 / SQL 里引用的对象没了 → 标签照样重建，查询时由该标签自己报错。
  ///
  /// 只恢复「配置」，不恢复查询结果：结果是一次性的，重启后重查更便宜，
  /// 也避免把几十万行塞进设置文件。
  fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let mut session = self.app.read(cx).settings.session.clone().normalized();
    let missing = session.retain_existing();
    if !missing.is_empty() {
      log::info!("上次会话有 {} 个数据源已不存在，已跳过", missing.len());
      // 直接写盘而不是走 `persist_session`：那一刻 `db_list` 还是空的，
      // 按快照回写会把「还剩几个有效数据源」一起抹掉。
      self.app.update(cx, |state, _| {
        state.settings.session = session.clone();
        if let Err(err) = state.settings_service.save(&state.settings) {
          log::warn!("保存会话失败: {err}");
        }
      });
    }
    if session.is_empty() {
      return;
    }

    log::info!(
      "恢复上次会话：{} 个数据源、{} 个标签",
      session.sources.len(),
      session.tabs.len()
    );

    let mut source_ids: Vec<String> = Vec::with_capacity(session.sources.len());
    for payload in &session.sources {
      // `persist = false`：这批数据源本来就在设置文件里，不必回写。
      source_ids.push(self.open_payload_inner(payload.clone(), false, cx));
    }

    if let Some(id) = session
      .active_source
      .and_then(|index| source_ids.get(index))
      .cloned()
    {
      self.app.update(cx, |state, cx| {
        state.db_list.activate(&id);
        cx.notify();
      });
    }

    let mut tab_ids: Vec<Option<String>> = Vec::with_capacity(session.tabs.len());
    for tab in &session.tabs {
      let Some(db_id) = source_ids.get(tab.source).cloned() else {
        // `normalized()` 已经丢掉这种标签；这里只是防呆，保持下标对齐。
        tab_ids.push(None);
        continue;
      };

      let tab_id = match tab.kind {
        SessionTabKind::Table => self.restore_table_tab(&db_id, tab, window, cx),
        SessionTabKind::Query => self.restore_query_tab(&db_id, tab, window, cx),
      };

      // 一律先记为「待取数」，包括激活的那个：紧接着的 `select_tab` 会把
      // 激活标签从集合里取走并查一次，其余留到用户第一次点开。
      self.pending_refresh.insert(tab_id.clone());
      tab_ids.push(Some(tab_id));
    }

    // 激活项交给 `select_tab`：它会顺带把「待刷新」的激活标签查出来。
    // 会话里没记激活项时退回 `open_table` / `open_query` 产生的当前标签。
    let active = session
      .active_tab
      .and_then(|index| tab_ids.get(index).cloned())
      .flatten()
      .or_else(|| self.app.read(cx).tabs.active_id.clone());
    if let Some(id) = active {
      self.select_tab(&id, cx);
    }
  }

  fn restore_table_tab(
    &mut self,
    db_id: &str,
    tab: &SessionTab,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> String {
    let app = self.app.clone();
    let tab_id = app.update(cx, |state, cx| {
      let id = state
        .tabs
        .open_table(db_id, &tab.target, tab.schema.as_deref(), &tab.display_name);
      cx.notify();
      id
    });

    // 同一张表可能已在另一个标签里打开（`open_table` 去重），那就复用视图。
    if !self.views.contains_key(&tab_id) {
      let view_state = crate::table_data::TableViewState::new_table(
        db_id,
        &tab.target,
        tab.schema.as_deref(),
        &tab.display_name,
      );
      let app_for_view = app.clone();
      let entity = cx.new(|cx| TableView::new(app_for_view, view_state, window, cx));
      self.views.insert(tab_id.clone(), TabView::Table(entity));
    }
    tab_id
  }

  fn restore_query_tab(
    &mut self,
    db_id: &str,
    tab: &SessionTab,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> String {
    let app = self.app.clone();
    let tab_id = app.update(cx, |state, cx| {
      let id = state.tabs.open_query(db_id, &tab.sql);
      // `open_query` 按当前数量生成「查询 N」，恢复时要还原用户看到的标题。
      if let Some(restored) = state.tabs.tab_mut(&id) {
        restored.display_name = tab.display_name.clone();
      }
      cx.notify();
      id
    });

    let app_for_view = app.clone();
    let entity = cx.new(|cx| QueryView::new(app_for_view, tab_id.clone(), window, cx));
    self.views.insert(tab_id.clone(), TabView::Query(entity));
    tab_id
  }

  // ------------------------------------------------------------ 数据源切换

  /// 切换当前数据源：侧栏改显示它的结构树，内容区切到它最近用过的标签。
  ///
  /// 多文件场景的唯一入口（侧栏顶部的列表）。tree 与内容都跟着走，避免
  /// 「树是 A 的表是 B」这种错位。
  pub fn activate_source(&mut self, db_id: &str, cx: &mut Context<Self>) {
    let entry = self.app.update(cx, |state, cx| {
      if !state.db_list.activate(db_id) {
        return None;
      }
      state.persist_session();
      cx.notify();
      state.db_list.entry(db_id).cloned()
    });
    let Some(entry) = entry else {
      return;
    };

    // 侧栏现在同时展示所有数据源，切换只需把内容区对到该库最近用过的标签。
    let last = self
      .app
      .read(cx)
      .tabs
      .tabs
      .iter()
      .rev()
      .find(|tab| tab.db_id == entry.id)
      .map(|tab| tab.id.clone());

    match last {
      Some(tab_id) => self.select_tab(&tab_id, cx),
      None => {
        self.app.update(cx, |state, cx| {
          state.tabs.active_id = None;
          cx.notify();
        });
        cx.notify();
      }
    }
  }

  /// 关闭数据源：连带关掉它的标签，驱逐连接与表缓存，侧栏移除它的根。
  ///
  /// 不提供「保留标签但关闭数据源」的中间态：标签绑死 `db_id`，数据源没了
  /// 之后再执行查询只会得到「未打开任何数据源」，不如一起关掉。
  pub fn close_source(&mut self, db_id: &str, cx: &mut Context<Self>) {
    let name = self
      .app
      .read(cx)
      .db_list
      .entry(db_id)
      .map(|entry| entry.display_name.clone())
      .unwrap_or_else(|| db_id.to_string());

    let was_active = self.app.read(cx).db_list.active_id.as_deref() == Some(db_id);

    let tab_ids: Vec<String> = self
      .app
      .read(cx)
      .tabs
      .tabs
      .iter()
      .filter(|tab| tab.db_id == db_id)
      .map(|tab| tab.id.clone())
      .collect();
    for tab_id in tab_ids {
      self.close_tab(&tab_id, cx);
    }

    self.app.update(cx, |state, cx| {
      if let Some(payload) = state
        .db_list
        .entry(db_id)
        .map(|entry| entry.payload.clone())
      {
        state.service.evict(&payload);
      }
      state.db_list.remove(db_id);
      // 表数据缓存按 `db_id::target` 命名，整段删掉。
      let prefix = format!("{db_id}::");
      state.cache.retain(|key, _| !key.starts_with(&prefix));
      state.persist_session();
      cx.notify();
    });
    self
      .tree
      .update(cx, |view, cx| view.remove_source(db_id, cx));

    if was_active {
      match self
        .app
        .read(cx)
        .db_list
        .active()
        .map(|entry| entry.id.clone())
      {
        Some(next) => self.activate_source(&next, cx),
        None => {
          self.app.update(cx, |state, cx| {
            state.tabs.active_id = None;
            cx.notify();
          });
        }
      }
    }

    self.app.update(cx, |state, cx| {
      state.set_status(format!("已关闭 {name}"), cx)
    });
    cx.notify();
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

  fn open_payload(&mut self, payload: DialectPayload, cx: &mut Context<Self>) -> String {
    self.open_payload_inner(payload, true, cx)
  }

  /// 打开数据源的实现。`persist = false` 只用于启动恢复（见 [`Self::restore_session`]）。
  fn open_payload_inner(
    &mut self,
    payload: DialectPayload,
    persist: bool,
    cx: &mut Context<Self>,
  ) -> String {
    let db_id = self
      .app
      .update(cx, |state, cx| state.open_source(payload.clone(), cx));

    if persist {
      self.app.update(cx, |state, _| state.persist_session());
    }

    // 新打开（或重新激活）的数据源要把内容区切到它自己的标签上；
    // 它还没开过标签就清空激活项，让内容区显示空状态而不是别的库的表。
    self.app.update(cx, |state, cx| {
      state.tabs.active_id = state
        .tabs
        .tabs
        .iter()
        .rev()
        .find(|tab| tab.db_id == db_id)
        .map(|tab| tab.id.clone());
      cx.notify();
    });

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
    // 加载任务里还要用一次 id；方法本身也要把它返回给调用方（恢复流程要按
    // 顺序拿到 id 才能重建标签），所以这里留一份克隆。
    let db_id_for_load = db_id.clone();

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
          let (schema_map, default_database) = app_service::schema_index(&columns);
          let is_active =
            root.app.read(cx).db_list.active_id.as_deref() == Some(db_id_for_load.as_str());
          let display_name = root
            .app
            .read(cx)
            .db_list
            .entry(&db_id_for_load)
            .map(|entry| entry.display_name.clone())
            .unwrap_or_else(|| db_id_for_load.clone());
          let dialect = payload_for_meta.dialect.clone();

          // 所有源都进同一棵树：侧栏不再需要「只显示当前库」的取舍。
          tree.update(cx, |view, cx| {
            view.load_source(&db_id_for_load, &display_name, &dialect, &node, cx)
          });
          let count = tree.read(cx).table_count(&db_id_for_load);

          root.app.update(cx, |state, cx| {
            state.db_list.set_schema_map(
              &db_id_for_load,
              to_schema_map(schema_map),
              default_database.clone(),
            );
            if is_active {
              state.set_status(format!("已打开 · {count} 张表"), cx);
            }
          });
        }
        Err(err) => {
          log::warn!(
            "打开数据源失败（{}）: {err}",
            payload_for_meta.path.as_deref().unwrap_or("-")
          );
          root.app.update(cx, |state, cx| {
            state.set_status(format!("打开失败: {err}"), cx);
          });
        }
      });
    })
    .detach();

    db_id
  }

  // ---------------------------------------------------------------- 标签页

  fn open_node(&mut self, db_id: &str, node: &DbNode, window: &mut Window, cx: &mut Context<Self>) {
    if !node.kind.is_openable() {
      return;
    }

    // 打开别处数据源里的表时先把它切成当前源：后续查询、补全、状态栏都
    // 按 `db_list.active` 走，否则会出现「表是 B 的、当前源还是 A」。
    self.activate_source(db_id, cx);

    // 旧版对 schema 节点打开的是 information_schema 表格视图；
    // P1 直接按 `schema.` 前缀查树下的表，避免为一个视图再写一条命令。
    let (target, display) = match node.kind {
      NodeKind::Schema => (format!("{}.*", node.id), format!("{} （结构）", node.name)),
      _ => (node.id.clone(), node.name.clone()),
    };

    let app = self.app.clone();
    let tab_id = app.update(cx, |state, cx| {
      let id = state.tabs.open_table(db_id, &target, None, &display);
      cx.notify();
      id
    });

    if self.views.contains_key(&tab_id) {
      cx.notify();
      return;
    }

    let view_state = crate::table_data::TableViewState::new_table(db_id, &target, None, &display);
    let entity = cx.new(|cx| TableView::new(app, view_state, window, cx));
    entity.update(cx, |view, cx| view.refresh(cx));

    self.views.insert(tab_id, TabView::Table(entity));
    // 新标签本身就是「会话变化」，即时落盘：进程被杀也还能恢复。
    self.app.update(cx, |state, _| state.persist_session());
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
    self.app.update(cx, |state, _| state.persist_session());
    cx.notify();
  }

  /// 关闭标签。当前标签被关掉时按「左邻居优先」激活下一个。
  pub fn close_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
    self.views.remove(tab_id);
    self.pending_refresh.remove(tab_id);
    self.app.update(cx, |state, cx| {
      state.tabs.close(tab_id);
      state.persist_session();
      cx.notify();
    });
    cx.notify();
  }

  fn select_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
    let db_id = self
      .app
      .read(cx)
      .tabs
      .tab(tab_id)
      .map(|tab| tab.db_id.clone());

    self.app.update(cx, |state, cx| {
      state.tabs.active_id = Some(tab_id.to_string());
      // 标签绑定数据源：点标签时当前源跟着走，侧栏的铜色刻度才知道该标在
      // 哪一行（v2 里所有源同时可见，不存在「换一棵树」的动作）。
      if let Some(db_id) = &db_id {
        state.db_list.activate(db_id);
      }
      state.persist_session();
      cx.notify();
    });

    // 恢复时只查激活标签，其余在这里补查（见 `restore_session`）。
    if self.pending_refresh.remove(tab_id)
      && let Some(TabView::Table(view)) = self.views.get(tab_id).cloned()
    {
      log::debug!("恢复的标签首次取数: {tab_id}");
      view.update(cx, |view, cx| view.refresh(cx));
    }
    cx.notify();
  }

  /// 重排标签（拖拽或右键「左移 / 右移」）。
  pub fn move_tab(&mut self, tab_id: &str, to: usize, cx: &mut Context<Self>) {
    let changed = self.app.update(cx, |state, cx| {
      let changed = state.tabs.move_tab(tab_id, to);
      if changed {
        // 标签顺序是会话的一部分：不保存的话重启后顺序会退回打开顺序。
        state.persist_session();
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
    let has_active = active.is_some();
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
    let has_source = self.app.read(cx).db_list.active().is_some();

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
          // Sidebar：一棵树装下所有数据源（搜索、列表头、空状态都在树视图里）。
          .child(
            div()
              .w(px(272.))
              .h_full()
              .min_h_0()
              .border_r_1()
              .border_color(cx.theme().sidebar_border)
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
                  // 没有激活标签就显示空状态：多数据源下「有标签但没选中」
                  // 是正常状态（刚切到一个还没开过标签的库）。
                  .when(!has_active, |this| {
                    this.child(self.render_empty_state(muted, has_source))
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

  fn render_empty_state(&self, muted: gpui_kit::Hsla, has_source: bool) -> impl IntoElement {
    // 已恢复数据源但没有标签时，别再提示「打开一个数据源」——那会让人以为
    // 上次的会话没恢复成功。
    let (title, hint) = if has_source {
      (
        "从左侧选择一个表开始浏览",
        "Ctrl-N 新建查询 · 双击表名直接打开",
      )
    } else {
      (
        "打开一个 .duckdb 或文件夹开始浏览",
        "Ctrl-N 新建查询 · Ctrl-Shift-O 打开文件夹",
      )
    };

    gpui_kit::component::v_flex()
      .size_full()
      .items_center()
      .justify_center()
      .gap_2()
      .text_color(muted)
      .child(Icon::new(IconName::Database).small())
      .child(div().text_sm().child(title))
      .child(div().text_xs().child(hint))
  }
}

/// `app-service` 的索引类型与 UI 的类型是同一个（`BTreeMap<String, ...>`），
/// 这里只做一次显式转换，避免两边定义漂移时静默通过。
fn to_schema_map(index: app_service::SchemaIndex) -> SchemaMap {
  index
}

/// `Arc` 引入仅为保持与 `AppState` 的字段类型一致；此处显式标注避免告警。
const _: Option<Arc<AppState>> = None;
