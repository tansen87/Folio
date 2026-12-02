//! 数据库树（v2）：一棵树装下所有数据源。
//!
//! 与 v1 的差别是结构性的：数据源不再是树上方的一块列表，而是树的根节点。
//! 于是「切换数据源」和「展开一个库」变成同一个动作，搜索也能一次覆盖
//! 文件名、schema、表和列。设计稿见 `docs/design/sidebar.html`。
//!
//! 三个实现要点：
//!
//! 1. **节点 id 要带数据源前缀**。不同库里可能有同名表（`main.t1`），
//!    路径 id 直接放进同一个 `TreeState` 会撞车。这里用 `db_id + SEP + path`
//!    作为视图 id，原始 path 仍是查询目标。
//! 2. **树只负责显示**。过滤、计数都在 [`SourceTree`] 里做（纯函数、可单测），
//!    本模块只把结果摊平成 `TreeItem` 并渲染。
//! 3. **点击语义**：点数据源根 = 切换当前数据源（同时由 Kit 负责折叠/展开）；
//!    双击表 = 打开数据页；右键菜单保留复制路径、打开、新建查询、关闭数据源。

use std::collections::HashMap;
use std::rc::Rc;

use connector::types::TreeNode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tree::{Tree, TreeEntry, TreeItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
  Styled as _, Window, div, px,
};

use crate::state::{AppState, TabKind};
use crate::tree_data::{DbNode, NodeKind, SourceTree};

/// 视图 id 的分隔符。用控制字符：文件路径与表名里都不会出现它。
const SEP: char = '\u{1f}';
/// 行高：根 / schema·表 / 列。
const H_ROOT: f32 = 32.;
const H_NODE: f32 = 28.;
const H_COLUMN: f32 = 24.;
/// 前缀缩进（根 / schema / 表 / 列），步长 12。
///
/// 列的 44 是「对齐表名前面的图标左缘」：列行没有折叠箭头和图标，若按再缩
/// 一级算会落在表名右边，看起来像表名后面拖出来的一列数据。对齐图标之后，
/// 列名与表名的文字起点差 24（图标 + 间距），层级靠字号与颜色区分。
const INDENT: [f32; 4] = [0., 12., 24., 44.];

/// 树上的交互请求。所有涉及节点的请求都带 `db_id`：树里同时有多个库，
/// 只给路径无法判断是哪一个。
#[derive(Debug, Clone)]
pub enum TreeRequest {
  /// 切换当前数据源（点根节点）。
  Activate {
    db_id: String,
  },
  /// 打开节点（双击表 / 右键「打开」）。
  Open {
    db_id: String,
    node: DbNode,
  },
  /// 右键「打开」：只有路径，交给外层去树里查节点。
  OpenPath {
    db_id: String,
    path: String,
  },
  CopyPath(String),
  NewQuery {
    db_id: String,
  },
  /// 关闭数据源（连同它的标签）。
  CloseSource {
    db_id: String,
  },
  /// 弹出系统「打开文件」对话框（工具栏的 +）。
  OpenFile,
  LoadCsv,
}

/// 交互出口。带上 `&mut Window`：打开节点要新建视图实体，而建实体需要窗口。
pub type TreeSink = Rc<dyn Fn(TreeRequest, &mut Window, &mut App)>;

/// 节点双击回调。
pub type EntryClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// 侧栏树。
pub struct DbTreeView {
  app: Entity<AppState>,
  tree_state: Entity<gpui_kit::component::tree::TreeState>,
  search: Entity<InputState>,
  /// 已打开的数据源，顺序即打开顺序。
  sources: Vec<SourceTree>,
  /// 视图 id → (db_id, 节点副本)，供渲染与右键菜单取节点信息。
  index: HashMap<String, (String, DbNode)>,
  /// 当前过滤命中的节点数；空查询时为 0。
  matches: usize,
  sink: Option<TreeSink>,
}

impl DbTreeView {
  pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let search = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder("搜索数据源和表")
        .clean_on_escape()
    });

    // 过滤是纯内存操作，按键即重建，不做防抖（与 v1 一致）。
    cx.subscribe(&search, |this, _, event, cx| {
      if matches!(event, InputEvent::Change) {
        this.rebuild(true, cx);
      }
    })
    .detach();

    let tree_state = cx.new(|cx| gpui_kit::component::tree::TreeState::new(cx));

    Self {
      app,
      tree_state,
      search,
      sources: Vec::new(),
      index: HashMap::new(),
      matches: 0,
      sink: None,
    }
  }

  pub fn set_sink(&mut self, sink: TreeSink) {
    self.sink = Some(sink);
  }

  pub fn is_empty(&self) -> bool {
    self.sources.is_empty()
  }

  pub fn source_count(&self) -> usize {
    self.sources.len()
  }

  /// 某个数据源的表数（状态栏用）。
  pub fn table_count(&self, db_id: &str) -> usize {
    self
      .sources
      .iter()
      .find(|source| source.db_id == db_id)
      .map(SourceTree::table_count)
      .unwrap_or(0)
  }

  /// 在某个数据源里按原始 id（`TreeNode.path`）查节点。
  pub fn find(&self, db_id: &str, node_id: &str) -> Option<&DbNode> {
    let source = self.sources.iter().find(|source| source.db_id == db_id)?;
    find_node(&source.roots, node_id).or_else(|| {
      source
        .openable_root
        .as_ref()
        .filter(|node| node.id == node_id)
    })
  }

  /// 加载（或刷新）一个数据源的结构。
  pub fn load_source(
    &mut self,
    db_id: &str,
    display_name: &str,
    dialect: &str,
    root: &TreeNode,
    cx: &mut Context<Self>,
  ) {
    let source = SourceTree::new(db_id, display_name, dialect, root);
    match self.sources.iter_mut().find(|item| item.db_id == db_id) {
      Some(existing) => *existing = source,
      None => self.sources.push(source),
    }
    self.rebuild(true, cx);
  }

  /// 移除一个数据源（关闭文件后）。
  pub fn remove_source(&mut self, db_id: &str, cx: &mut Context<Self>) {
    self.sources.retain(|source| source.db_id != db_id);
    self.rebuild(true, cx);
  }

  pub fn clear(&mut self, cx: &mut Context<Self>) {
    self.sources.clear();
    self.rebuild(true, cx);
  }

  /// 全部展开 / 全部折叠。
  pub fn expand_all(&mut self, cx: &mut Context<Self>) {
    self.rebuild(true, cx);
  }

  pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
    self.rebuild(false, cx);
  }

  fn view_id(db_id: &str, node_id: &str) -> String {
    format!("{db_id}{SEP}{node_id}")
  }

  /// 重建 TreeItem 列表。`expand` 为真时根与 schema 都展开。
  fn rebuild(&mut self, expand: bool, cx: &mut Context<Self>) {
    let query = self.search.read(cx).value().trim().to_lowercase();

    let mut visible: Vec<SourceTree> = Vec::with_capacity(self.sources.len());
    let mut matches = 0;
    for source in &self.sources {
      if let Some(filtered) = source.filtered(&query) {
        matches += source.count_matches(&query);
        visible.push(filtered);
      }
    }
    self.matches = matches;

    // 搜索时强制展开，否则命中的列藏在折叠行里，等于没搜到。
    let expand = expand || !query.is_empty();

    self.index.clear();
    let items: Vec<TreeItem> = visible
      .iter()
      .map(|source| self.source_item(source, expand))
      .collect();

    self.tree_state.update(cx, |state, cx| {
      state.set_items(items, cx);
      if !query.is_empty() {
        state.set_selected_index(Some(0), cx);
      }
    });
    cx.notify();
  }

  fn source_item(&mut self, source: &SourceTree, expand: bool) -> TreeItem {
    let root_id = Self::view_id(&source.db_id, "");
    let root = DbNode {
      id: String::new(),
      name: source.display_name.clone(),
      kind: NodeKind::Source,
      detail: source.meta(),
      children: Vec::new(),
    };
    self
      .index
      .insert(root_id.clone(), (source.db_id.clone(), root));

    let children: Vec<TreeItem> = source
      .roots
      .iter()
      .map(|node| self.node_item(&source.db_id, node, expand))
      .collect();

    let mut item = TreeItem::new(root_id, source.display_name.clone());
    if !children.is_empty() {
      item = item.children(children).expanded(expand);
    }
    item
  }

  fn node_item(&mut self, db_id: &str, node: &DbNode, expand: bool) -> TreeItem {
    let id = Self::view_id(db_id, &node.id);
    self
      .index
      .insert(id.clone(), (db_id.to_string(), node.clone()));

    let mut item = TreeItem::new(id, node.name.clone());
    if !node.children.is_empty() {
      let children: Vec<TreeItem> = node
        .children
        .iter()
        .map(|child| self.node_item(db_id, child, expand))
        .collect();
      item = item.children(children).expanded(expand);
    }
    item
  }

  // ------------------------------------------------------------------ 渲染

  fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let field = theme.sidebar_accent;
    let sink = self.sink.clone();

    gpui_kit::component::h_flex()
      .flex_none()
      .gap_2()
      .px_3()
      .pt_2()
      .pb_2()
      .child(
        div()
          .flex_1()
          .min_w_0()
          .h(px(28.))
          .px_2()
          .gap_2()
          .rounded(px(6.))
          .bg(field)
          .flex()
          .items_center()
          .child(
            Icon::new(IconName::Search)
              .xsmall()
              .text_color(theme.sidebar_foreground.opacity(0.55)),
          )
          .child(
            Input::new(&self.search)
              .appearance(false)
              .bordered(false)
              .h(px(28.))
              .flex_1(),
          ),
      )
      .child(
        Button::new("tree-open-file")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::Plus))
          .tooltip("打开文件（Ctrl-O）")
          .on_click(cx.listener(move |_, _, window, cx| {
            emit(&sink, TreeRequest::OpenFile, window, cx);
          })),
      )
  }

  fn render_head(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let searching = !self.search.read(cx).value().trim().is_empty();
    let label = if searching {
      format!("{} 个匹配", self.matches)
    } else {
      format!("{} 个数据源", self.sources.len())
    };
    let hint = theme.sidebar_foreground.opacity(0.55);

    gpui_kit::component::h_flex()
      .flex_none()
      .h(px(28.))
      .px_3()
      .gap_1()
      .items_center()
      .border_b_1()
      .border_color(theme.sidebar_border)
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_size(px(10.5))
          .text_color(hint)
          .child(SharedString::from(label)),
      )
      .child(
        Button::new("tree-expand")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::ChevronsUpDown).xsmall())
          .tooltip("全部展开")
          .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
      )
      .child(
        Button::new("tree-collapse")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::ChevronsDownUp).xsmall())
          .tooltip("全部折叠")
          .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
      )
  }

  fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let sink = self.sink.clone();

    gpui_kit::component::v_flex()
      .flex_1()
      .min_h_0()
      .items_center()
      .justify_center()
      .gap_2()
      .pb_10()
      .child(
        Icon::new(IconName::Database)
          .small()
          .text_color(theme.sidebar_foreground.opacity(0.35)),
      )
      .child(
        div()
          .text_size(px(11.5))
          .text_color(theme.sidebar_foreground.opacity(0.6))
          .child("还没有打开数据源"),
      )
      .child(
        Button::new("tree-empty-open")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::Plus).xsmall())
          .label("打开文件")
          .on_click(cx.listener(move |_, _, window, cx| {
            emit(&sink, TreeRequest::OpenFile, window, cx);
          })),
      )
  }

  /// 渲染单个树节点。
  ///
  /// 只借用 `&App`：调用点在 `Tree` 的渲染闭包里，那里已经持有 `&mut App`。
  fn render_item(&self, node_id: &str, entry: &TreeEntry, selected: bool, cx: &App) -> ListItem {
    let theme = cx.theme();
    let ink = theme.sidebar_foreground;
    let muted = ink.opacity(0.55);
    let brass = theme.sidebar_primary;

    let Some((db_id, node)) = self.index.get(node_id) else {
      return ListItem::new(node_id.to_string());
    };
    let depth = entry.depth().min(3);
    let is_source = matches!(node.kind, NodeKind::Source);
    let is_column = matches!(node.kind, NodeKind::Column);
    let is_active = is_source
      && self
        .app
        .read(cx)
        .db_list
        .active_id
        .as_deref()
        .is_some_and(|id| id == db_id);

    let height = if is_source {
      H_ROOT
    } else if is_column {
      H_COLUMN
    } else {
      H_NODE
    };

    // 双击打开：表 / 视图 / 文件 / schema。单文件数据源的根自身就是表，
    // 也响应双击；其余数据源根与列不响应。
    let openable_root = if is_source {
      self
        .sources
        .iter()
        .find(|source| source.db_id.as_str() == db_id.as_str())
        .and_then(|source| source.openable_root.clone())
    } else {
      None
    };
    let double_click: Option<EntryClickHandler> = openable_root
      .or_else(|| Some(node.clone()).filter(|node| node.kind.is_openable()))
      .map(|node| {
        let db_id = db_id.clone();
        let sink = self.sink.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
          emit(
            &sink,
            TreeRequest::Open {
              db_id: db_id.clone(),
              node: node.clone(),
            },
            window,
            cx,
          );
        }) as Rc<dyn Fn(&mut Window, &mut App)>
      });

    // 单击根节点切换当前数据源；Kit 自己负责折叠/展开与选中。
    let activate = if is_source {
      let db_id = db_id.clone();
      let sink = self.sink.clone();
      Some(Rc::new(move |window: &mut Window, cx: &mut App| {
        emit(
          &sink,
          TreeRequest::Activate {
            db_id: db_id.clone(),
          },
          window,
          cx,
        );
      }) as Rc<dyn Fn(&mut Window, &mut App)>)
    } else {
      None
    };

    let mut row = gpui_kit::component::h_flex()
      .w_full()
      .min_w_0()
      .items_center()
      .gap_2()
      .pl(px(INDENT[depth]));

    // 签名细节：当前数据源的根行内留一道 2×16 铜色刻度。所有行都留出这
    // 2px（含列），切换数据源时整棵树不会横跳。
    row = row.child(
      div()
        .w(px(2.))
        .h(px(16.))
        .rounded(px(1.))
        .when(is_source && is_active, |this| this.bg(brass)),
    );

    if !is_column {
      // 折叠箭头由我们画：gpui-base 只提供 entry 状态，不负责视觉。
      row = row.child(if entry.is_folder() {
        Icon::new(if entry.is_expanded() {
          IconName::ChevronDown
        } else {
          IconName::ChevronRight
        })
        .xsmall()
        .text_color(muted)
      } else {
        Icon::new(IconName::ChevronRight)
          .xsmall()
          .text_color(theme.sidebar.opacity(0.))
      });

      let icon = if is_source {
        source_icon(&node.name)
      } else {
        node.kind.icon()
      };
      row = row.child(Icon::new(icon).xsmall().text_color(if is_active {
        theme.sidebar_foreground
      } else {
        muted
      }));
    }

    let label = div()
      .flex_1()
      .min_w_0()
      .truncate()
      .text_size(px(if is_column { 12. } else { 12.5 }))
      .text_color(if is_source { ink } else { ink.opacity(0.86) })
      .when(is_source || (is_column && selected), |this| {
        this.font_weight(gpui_kit::FontWeight::SEMIBOLD)
      })
      .child(SharedString::from(node.name.clone()));

    row = row.child(label);

    if !is_column {
      let meta = if is_source {
        node.detail.clone()
      } else {
        match node.kind {
          NodeKind::Table | NodeKind::View => Some(format!("{} 列", node.children.len())),
          _ => None,
        }
      };
      row = row.when_some(meta, |this, meta| {
        this.child(
          div()
            .flex_none()
            .text_size(px(10.5))
            .text_color(muted)
            .child(SharedString::from(meta)),
        )
      });
    }

    if is_column {
      row = row
        .child(
          div()
            .flex_none()
            .w(px(52.))
            .text_size(px(10.5))
            .text_color(muted)
            .child(SharedString::from(node.detail.clone().unwrap_or_default())),
        )
        .pr(px(8.));
    }

    if is_source {
      let close_id = db_id.clone();
      let sink = self.sink.clone();
      row = row.child(
        Button::new(SharedString::from(format!("close-source-{db_id}")))
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::X).xsmall())
          .tooltip("关闭数据源（连同它的标签）")
          .opacity(if is_active { 1. } else { 0.35 })
          .on_click(move |_, window, cx: &mut App| {
            emit(
              &sink,
              TreeRequest::CloseSource {
                db_id: close_id.clone(),
              },
              window,
              cx,
            );
          }),
      );
    }

    // 选中态自己画：`ListItem.selected` 走的是 Kit 的 list_active / accent，
    // 在某些主题下偏冷（浅蓝灰），和「白卡」的设计语言冲突。这里只借它的
    // 点击与悬停，选中用一层白底 + 细边框表达。
    let row = row
      .rounded(px(5.))
      .border_1()
      .border_color(if selected {
        theme.sidebar_border
      } else {
        theme.sidebar.opacity(0.)
      })
      .when(selected, |this| this.bg(theme.background));

    ListItem::new(node_id.to_string())
      .selected(false)
      .h(px(height))
      .py_0()
      .mx(px(4.))
      .px(px(0.))
      .rounded(px(5.))
      .on_mouse_down(gpui_kit::MouseButton::Left, move |event, window, cx| {
        if event.click_count >= 2 {
          if let Some(handler) = double_click.as_ref() {
            handler(window, cx);
          }
        } else if let Some(handler) = activate.as_ref() {
          handler(window, cx);
        }
      })
      .child(row)
  }
}

impl Render for DbTreeView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    // 只取色值（`Hsla` 是 Copy）：持有 `&Theme` 会挡住后面 `render_empty(cx)`
    // 需要的可变借用。
    let paper = cx.theme().sidebar;
    let view = cx.entity();
    let sink = self.sink.clone();

    let body = if self.sources.is_empty() {
      self.render_empty(cx).into_any_element()
    } else {
      div()
        .flex_1()
        .min_h_0()
        .child(
          Tree::new(
            &self.tree_state,
            move |_ix, entry, selected, _window, cx| {
              view
                .read(cx)
                .render_item(&entry.item().id, entry, selected, &*cx)
            },
          )
          .context_menu(move |_ix, entry, menu, _window, _cx| {
            let raw = entry.item().id.to_string();
            let (db_id, node_id) = raw
              .split_once(SEP)
              .map(|(db, node)| (db.to_string(), node.to_string()))
              .unwrap_or((raw.clone(), String::new()));
            let is_source = node_id.is_empty();
            let sink_for_menu = sink.clone();

            let menu = menu
              .item(PopupMenuItem::new("复制路径").on_click({
                let path = if is_source {
                  db_id.clone()
                } else {
                  node_id.clone()
                };
                move |_, _, cx: &mut App| {
                  cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path.clone()));
                }
              }))
              .when(!is_source, |this| {
                this.item(PopupMenuItem::new("打开").on_click({
                  let db_id = db_id.clone();
                  let node_id = node_id.clone();
                  let sink = sink_for_menu.clone();
                  move |_, window, cx: &mut App| {
                    emit(
                      &sink,
                      TreeRequest::OpenPath {
                        db_id: db_id.clone(),
                        path: node_id.clone(),
                      },
                      window,
                      cx,
                    );
                  }
                }))
              })
              .separator()
              .item(PopupMenuItem::new("新建查询").on_click({
                let db_id = db_id.clone();
                let sink = sink_for_menu.clone();
                move |_, window, cx: &mut App| {
                  emit(
                    &sink,
                    TreeRequest::NewQuery {
                      db_id: db_id.clone(),
                    },
                    window,
                    cx,
                  );
                }
              }))
              .item(PopupMenuItem::new("导入 CSV").on_click({
                let sink = sink_for_menu.clone();
                move |_, window, cx: &mut App| emit(&sink, TreeRequest::LoadCsv, window, cx)
              }));

            if is_source {
              let db_id = db_id.clone();
              let sink = sink_for_menu.clone();
              menu
                .separator()
                .item(
                  PopupMenuItem::new("关闭数据源").on_click(move |_, window, cx: &mut App| {
                    emit(
                      &sink,
                      TreeRequest::CloseSource {
                        db_id: db_id.clone(),
                      },
                      window,
                      cx,
                    );
                  }),
                )
            } else {
              menu
            }
          })
          .size_full(),
        )
        .into_any_element()
    };

    gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
      .bg(paper)
      .child(self.render_toolbar(cx))
      .child(self.render_head(cx))
      .child(body)
  }
}

fn emit(sink: &Option<TreeSink>, request: TreeRequest, window: &mut Window, cx: &mut App) {
  if let Some(sink) = sink {
    sink(request, window, cx);
  }
}

/// 根节点图标按文件名后缀猜：`.duckdb` 是库，其余当单文件表格。
fn source_icon(name: &str) -> IconName {
  let lower = name.to_lowercase();
  if lower.ends_with(".duckdb") || lower.ends_with(".db") {
    IconName::Database
  } else if lower.ends_with(".csv") || lower.ends_with(".xlsx") || lower.ends_with(".parquet") {
    IconName::FileSpreadsheet
  } else {
    IconName::Folder
  }
}

fn find_node<'a>(nodes: &'a [DbNode], id: &str) -> Option<&'a DbNode> {
  for node in nodes {
    if node.id == id {
      return Some(node);
    }
    if let Some(found) = find_node(&node.children, id) {
      return Some(found);
    }
  }
  None
}

/// 供外层判断节点种类（右键菜单的「打开」是否可用）。
pub fn is_openable(node: &DbNode) -> bool {
  node.kind.is_openable()
}

/// 把标签页类型映射到树节点种类，避免两处各写一遍 match。
pub fn tab_kind_for(node: &DbNode) -> TabKind {
  match node.kind {
    NodeKind::Schema => TabKind::Schema,
    _ => TabKind::Table,
  }
}
