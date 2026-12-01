//! 数据库树（P1-4）：搜索、展开/折叠、右键菜单。
//!
//! 替代 `TreeView.tsx`（366 行 headless-tree）与 `sidebar/index.tsx`。
//!
//! 实现要点：
//!
//! - 折叠状态由 Kit 的 `TreeState` 持有；搜索时重建整棵树并自动展开命中路径，
//!   这样用户不用手动逐层展开就能看到过滤结果。
//! - 节点渲染委托给 [`crate::tree_data`]，本模块只管交互。
//! - 右键菜单只有两个动作：复制路径、打开（对可打开节点）。

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tree::{Tree, TreeEntry};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
  Window, div, px,
};

use crate::state::{AppState, TabKind};
use crate::tree_data::{DbNode, DbTree, NodeKind};

/// 树上的交互请求。
#[derive(Debug, Clone)]
pub enum TreeRequest {
  /// 双击 / 回车打开节点。
  Open { node: DbNode },
  /// 复制节点路径。
  CopyPath(String),
  /// 右键菜单的「打开」：只带 id，由外层在自己的模型里查节点。
  OpenPath(String),
  /// 在某个数据源上新建查询标签。
  NewQuery { db_id: String },
  /// 导入 CSV（P2-5）：与数据源无关，由根视图弹对话框。
  LoadCsv,
}

/// 交互出口。带上 `&mut Window`：打开节点要新建视图实体，而建实体需要窗口。
pub type TreeSink = Rc<dyn Fn(TreeRequest, &mut Window, &mut App)>;

/// 节点上「双击」回调。抽成别名是为了让 `render_entry` 的签名可读。
pub type EntryClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// 树视图。
pub struct DbTreeView {
  /// 保留句柄以便后续（P2 的「在树中定位」）访问全局状态；P1 未直接读取。
  _app: Entity<AppState>,
  tree_state: Entity<gpui_kit::component::tree::TreeState>,
  search: Entity<InputState>,
  /// 当前展示的树（已应用搜索过滤）。
  tree: DbTree,
  db_id: Option<String>,
  /// 交互出口。
  sink: Option<TreeSink>,
}

impl DbTreeView {
  pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let search = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder("搜索表 / 列")
        .clean_on_escape()
    });

    // 搜索输入变化时重建树。防抖留到 P3：这里每次按键都重建，
    // 但重建只是内存里的结构过滤（不查库），代价可接受。
    cx.subscribe(&search, |this, _, event, cx| {
      if matches!(event, gpui_kit::component::input::InputEvent::Change) {
        this.apply_filter(cx);
      }
    })
    .detach();

    let tree_state = cx.new(|cx| gpui_kit::component::tree::TreeState::new(cx));

    Self {
      _app: app,
      tree_state,
      search,
      tree: DbTree::default(),
      db_id: None,
      sink: None,
    }
  }

  pub fn set_sink(&mut self, sink: TreeSink) {
    self.sink = Some(sink);
  }

  pub fn db_id(&self) -> Option<&str> {
    self.db_id.as_deref()
  }

  /// 按 id 在当前树里查节点（右键菜单的「打开」只有 id 可用）。
  pub fn find_node(&self, id: &str) -> Option<&DbNode> {
    find_node(&self.tree, id)
  }

  /// 加载某个数据源的结构树。
  pub fn load(&mut self, db_id: &str, tree: DbTree, cx: &mut Context<Self>) {
    self.db_id = Some(db_id.to_string());
    self.tree = tree;
    self.rebuild_tree_state(true, cx);
  }

  fn apply_filter(&mut self, cx: &mut Context<Self>) {
    self.rebuild_tree_state(false, cx);
  }

  /// 把 `DbTree` 变成 `TreeState` 需要的 `Vec<TreeItem>`。
  ///
  /// `expand_all`：首次加载时展开到 schema 层，让用户一眼看到表；
  /// 搜索时需要展开全部命中路径。
  fn rebuild_tree_state(&mut self, expand_all: bool, cx: &mut Context<Self>) {
    let query = self.search.read(cx).value().to_string();
    let filtered = self.tree.filter(&query);
    let searching = !query.trim().is_empty();

    let items: Vec<_> = filtered
      .roots
      .iter()
      .map(|node| to_tree_item(node, expand_all || searching))
      .collect();

    self.tree_state.update(cx, |state, cx| {
      state.set_items(items, cx);
      // 展开/折叠全部之后把焦点给树，让方向键立刻可用。
      if searching {
        state.set_selected_index(Some(0), cx);
      }
    });

    cx.notify();
  }

  pub fn expand_all(&mut self, cx: &mut Context<Self>) {
    let all = self.tree.all_ids();
    // `TreeState` 没有「按 id 展开」的批量接口，重建时带上展开标记即可。
    let items: Vec<_> = self
      .tree
      .roots
      .iter()
      .map(|n| to_tree_item(n, true))
      .collect();
    let _ = all;
    self
      .tree_state
      .update(cx, |state, cx| state.set_items(items, cx));
    cx.notify();
  }

  pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
    let items: Vec<_> = self
      .tree
      .roots
      .iter()
      .map(|n| to_tree_item(n, false))
      .collect();
    self
      .tree_state
      .update(cx, |state, cx| state.set_items(items, cx));
    cx.notify();
  }

  /// 渲染单个树节点。
  ///
  /// 刻意只借用 `&App`：调用点在 `Tree` 的渲染闭包里，那里已经持有
  /// `&mut App`，再传可变借用会与 `view.read(cx)` 冲突。
  fn render_item(&self, node_id: &str, entry: &TreeEntry, selected: bool, cx: &App) -> ListItem {
    let theme = cx.theme();
    let item = entry.item();
    let depth = entry.depth();

    // 只有列节点带类型说明，显示在右侧。
    let detail = entry_detail(&self.tree, &item.id);

    let icon = entry_icon(&self.tree, &item.id);

    // 双击打开：单机只选中（由 Kit 处理），双击才触发查询，
    // 与旧版 TreeView 的 `onDoubleClick` 一致。
    let double_click: Option<EntryClickHandler> = find_node(&self.tree, node_id)
      .filter(|node| node.kind.is_openable())
      .map(|node| {
        let node = node.clone();
        let sink = self.sink.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
          if let Some(sink) = &sink {
            sink(TreeRequest::Open { node: node.clone() }, window, cx);
          }
        }) as Rc<dyn Fn(&mut Window, &mut App)>
      });

    // `ListItem` 把 children 放进一个纵向容器，逐个 `.child()` 会变成
    // 「图标 / 名称 / 类型」三行。所以这里先拼成一行 `h_flex` 再交给它。
    let row = gpui_kit::component::h_flex()
      .w_full()
      .min_w_0()
      .items_center()
      .gap_1()
      .pl(px(depth as f32 * 14.))
      .child(Icon::new(icon).xsmall().text_color(theme.muted_foreground))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_sm()
          .child(item.label.clone()),
      )
      .when_some(detail, |this, detail| {
        this.child(
          div()
            .flex_shrink_0()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(detail),
        )
      });

    ListItem::new(node_id.to_string())
      .selected(selected)
      .h(px(24.))
      .on_mouse_down(gpui_kit::MouseButton::Left, move |event, window, cx| {
        if event.click_count >= 2
          && let Some(handler) = double_click.as_ref()
        {
          handler(window, cx);
        }
      })
      .child(row)
  }
}

impl Render for DbTreeView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;

    let tree_state = self.tree_state.clone();
    let view = cx.entity();
    let sink = self.sink.clone();
    let db_id = self.db_id.clone().unwrap_or_default();

    gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
      .child(
        div()
          .px_2()
          .py_1()
          .border_b_1()
          .border_color(border)
          .child(Input::new(&self.search)),
      )
      .child(
        gpui_kit::component::h_flex()
          .gap_1()
          .px_2()
          .py_1()
          .text_xs()
          .text_color(muted)
          .child(
            gpui_kit::component::button::Button::new("tree-expand")
              .ghost()
              .xsmall()
              .label("展开")
              .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
          )
          .child(
            gpui_kit::component::button::Button::new("tree-collapse")
              .ghost()
              .xsmall()
              .label("折叠")
              .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
          ),
      )
      .child(
        div().flex_1().min_h_0().child(
          Tree::new(
            &self.tree_state,
            move |_ix, entry, selected, _window, cx| {
              view
                .read(cx)
                .render_item(&entry.item().id, entry, selected, &*cx)
            },
          )
          .context_menu(move |_ix, entry, menu, _window, cx| {
            let path = entry.item().id.to_string();
            let openable = entry_icon_openable(&tree_state, &path, cx);
            let sink_for_menu = sink.clone();
            let db_id_for_menu = db_id.clone();

            menu
              .item(PopupMenuItem::new("Copy Path").on_click({
                let path = path.clone();
                move |_, _, cx: &mut App| {
                  cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path.clone()));
                }
              }))
              .when(openable, |this| {
                this.item(PopupMenuItem::new("Open").on_click({
                  let path = path.clone();
                  let sink = sink_for_menu.clone();
                  move |_, window, cx: &mut App| {
                    if let Some(sink) = &sink {
                      sink(TreeRequest::OpenPath(path.clone()), window, cx);
                    }
                  }
                }))
              })
              .separator()
              .item(PopupMenuItem::new("新建查询").on_click({
                let sink = sink_for_menu.clone();
                let db_id = db_id_for_menu.clone();
                move |_, window, cx: &mut App| {
                  if let Some(sink) = &sink {
                    sink(
                      TreeRequest::NewQuery {
                        db_id: db_id.clone(),
                      },
                      window,
                      cx,
                    );
                  }
                }
              }))
              .item(PopupMenuItem::new("导入 CSV").on_click({
                let sink = sink_for_menu.clone();
                move |_, window, cx: &mut App| {
                  if let Some(sink) = &sink {
                    sink(TreeRequest::LoadCsv, window, cx);
                  }
                }
              }))
          })
          .size_full(),
        ),
      )
  }
}

fn to_tree_item(node: &DbNode, expand: bool) -> gpui_kit::component::tree::TreeItem {
  let label = node.name.clone();
  let mut item = gpui_kit::component::tree::TreeItem::new(node.id.clone(), label);
  if !node.children.is_empty() {
    item = item.children(
      node
        .children
        .iter()
        .map(|child| to_tree_item(child, expand)),
    );
    // 深度 0（database / schema）默认展开，列不展开。
    item = item.expanded(expand);
  }
  item
}

fn find_node<'a>(tree: &'a DbTree, id: &str) -> Option<&'a DbNode> {
  fn walk<'a>(nodes: &'a [DbNode], id: &str) -> Option<&'a DbNode> {
    for node in nodes {
      if node.id == id {
        return Some(node);
      }
      if let Some(found) = walk(&node.children, id) {
        return Some(found);
      }
    }
    None
  }
  walk(&tree.roots, id)
}

fn entry_icon(tree: &DbTree, id: &str) -> gpui_kit::assets::IconName {
  find_node(tree, id)
    .map(|node| node.kind.icon())
    .unwrap_or(IconName::File)
}

fn entry_detail(tree: &DbTree, id: &str) -> Option<String> {
  find_node(tree, id).and_then(|node| node.detail.clone())
}

fn entry_icon_openable(
  state: &Entity<gpui_kit::component::tree::TreeState>,
  id: &str,
  cx: &mut App,
) -> bool {
  // 树状态里没有 node kind，只有 label/id。这里用 id 的段数粗判：
  // schema(1 段) / table(2 段) / column(3 段) 在 DuckDB 路径里固定如此。
  let _ = state;
  let _ = cx;
  id.split('.').count() >= 2
}

/// 供外层判断节点种类（右键菜单的 Open 是否可用）。
pub fn is_openable(node: &DbNode) -> bool {
  matches!(
    node.kind,
    NodeKind::Table | NodeKind::View | NodeKind::File(_) | NodeKind::Schema
  )
}

/// 把标签页类型映射到树节点种类，避免两处各写一遍 match。
pub fn tab_kind_for(node: &DbNode) -> TabKind {
  match node.kind {
    NodeKind::Schema => TabKind::Schema,
    _ => TabKind::Table,
  }
}
