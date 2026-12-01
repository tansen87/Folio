//! 根视图（P1-3）：ASide + Sidebar + Content + StatusBar。
//!
//! 对应迁移前 `Home.tsx` + `Layout.tsx` + `sidebar/index.tsx` 的骨架。
//!
//! ```text
//! ┌────┬───────────────────┬──────────────────────────────┐
//! │ 36 │ Sidebar（数据源树）│ Content（标签页 + 表格视图）  │
//! └────┴───────────────────┴──────────────────────────────┘
//! │ StatusBar：数据源 / 行数 / 耗时 / 主题                    │
//! ```
//!
//! 迁移前的左侧栏是 shadcn 的 724 行 sidebar 组件（折叠、拖拽宽度、移动端
//! 抽屉）。P1 只保留「固定宽度 + 可拖拽」，折叠与移动端布局不在本次范围。

use std::sync::Arc;

use app_service::dialect::DialectPayload;
use app_service::settings::ThemePreference;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, PathPromptOptions,
  Render, SharedString, Styled as _, Subscription, Window, div, px,
};

use crate::state::{AppState, TabKind};
use crate::theme;
use crate::tree_data::{DbTree, DbNode, NodeKind};
use crate::views::database_tree::{DbTreeView, TreeRequest};
use crate::views::table_view::TableView;

/// 根视图。
pub struct AppRoot {
  app: Entity<AppState>,
  tree: Entity<DbTreeView>,
  /// 内容区：每个标签页一个 `Entity<TableView>`，按 tab id 查找。
  table_views: Vec<(String, Entity<TableView>)>,
  /// `AppState` 的可观察订阅。持有它是为了让状态栏随状态变化重绘；
  /// drop 掉订阅就失效了，所以即使不直接读取也要保留字段。
  _status: Subscription,
}

impl AppRoot {
  pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let app = cx.new(|cx| AppState::new(cx));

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
          });
        }
      }));
    });

    // 状态栏跟随 AppState 变化刷新。
    let status = cx.observe(&app, |_, _, cx| cx.notify());

    Self {
      app,
      tree,
      table_views: Vec::new(),
      _status: status,
    }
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
    let db_id = self.app.update(cx, |state, cx| state.open_source(payload.clone(), cx));

    self.app.update(cx, |state, cx| {
      state.set_status(format!("正在读取 {} 的结构…", payload.path.clone().unwrap_or_default()), cx);
    });

    let service = self.app.read(cx).service.clone();
    let tree = self.tree.clone();

    cx.spawn(async move |this, cx| {
      let payload_for_query = payload.clone();
      let result = cx
        .background_executor()
        .spawn(async move {
          pollster::block_on(service.get_db(&payload_for_query))
        })
        .await;

      let _ = this.update(cx, |root, cx| match result {
        Ok(node) => {
          let tree_data = DbTree::from_tree_node(&node);
          let count = count_tables(&tree_data);
          tree.update(cx, |tree, cx| tree.load(&db_id, tree_data, cx));
          root.app.update(cx, |state, cx| {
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
    if matches!(node.kind, NodeKind::Column | NodeKind::Database | NodeKind::Root | NodeKind::Folder)
    {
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

    let view_state = crate::table_data::TableViewState::new(&db_id, &target, None, &display);
    let entity = cx.new(|cx| TableView::new(app, view_state, window, cx));
    entity.update(cx, |view, cx| view.refresh(cx));

    self.table_views.push((tab_id, entity));
  }

  fn active_tab_entity(&self, cx: &App) -> Option<Entity<TableView>> {
    let active_id = self.app.read(cx).tabs.active_id.clone()?;
    self
      .table_views
      .iter()
      .find(|(id, _)| id == &active_id)
      .map(|(_, view)| view.clone())
  }

  /// 供其它模块（以及测试）检查已打开的标签。
  pub fn tab_count(&self) -> usize {
    self.table_views.len()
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
    let active = self.active_tab_entity(cx);
    let status = self.app.read(cx).status.clone();
    let db_name = self
      .app
      .read(cx)
      .db_list
      .active()
      .map(|entry| entry.display_name.clone())
      .unwrap_or_else(|| "未打开数据源".into());

    gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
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
          // Content。
          .child(
            div()
              .flex_1()
              .min_w_0()
              .h_full()
              .when_some(active, |this, view| this.child(view))
              .when(
                self.table_views.is_empty(),
                |this| this.child(self.render_empty_state(muted)),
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
  fn render_empty_state(&self, muted: gpui_kit::Hsla) -> impl IntoElement {
    gpui_kit::component::v_flex()
      .size_full()
      .items_center()
      .justify_center()
      .gap_2()
      .text_color(muted)
      .child(Icon::new(IconName::Database).small())
      .child(div().text_sm().child("打开一个 .duckdb 或文件夹开始浏览"))
  }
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

/// 未使用，保留给 P2 的「新建查询标签」。
fn _tab_kind_label(kind: &TabKind) -> &'static str {
  match kind {
    TabKind::Table => "表",
    TabKind::Schema => "结构",
    TabKind::Query => "查询",
  }
}

/// `Arc` 引入仅为保持与 `AppState` 的字段类型一致；此处显式标注避免告警。
const _: Option<Arc<AppState>> = None;