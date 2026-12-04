//! Database tree (v2): one tree holds every data source.
//!
//! Structurally different from v1: sources are no longer a list above the tree - they are the
//! tree roots. "Switch source" and "expand a database" become the same gesture, and one search
//! covers file names, schemas, tables and columns. See `docs/design/sidebar.html`.
//!
//! Three implementation notes:
//!
//! 1. **Node ids carry a source prefix.** Two databases can have the same table (`main.t1`),
//!    and bare path ids would collide inside one `TreeState`. The view id is
//!    `db_id + SEP + path`; the raw path stays the query target.
//! 2. **The tree only renders.** Filtering and counting are pure functions in [`SourceTree`];
//!    this module just flattens the result into `TreeItem`s.
//! 3. **Click semantics:** clicking a source root switches the active source (Kit handles
//!    fold/unfold); double-clicking a table opens it; the context menu keeps copy-path, open,
//!    new query and close-source.

use std::collections::HashMap;
use std::rc::Rc;

use app_service::Text;
use app_service::i18n::Locale;
use datasource::types::TreeNode;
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
use crate::tree_data::{DbNode, NodeKind, SourceTree, copy_path_for};

/// Separator for view ids. A control character: paths and table names never contain it.
const SEP: char = '\u{1f}';
/// Row heights: root / schema·table / column.
const H_ROOT: f32 = 32.;
const H_NODE: f32 = 28.;
const H_COLUMN: f32 = 24.;
/// Prefix indents for rows that own a chevron and an icon: 12px per level.
///
/// Column rows have neither, so they use [`indent_for`] instead: their text is aligned with the
/// icon of the row above (the field list of a csv / parquet / xlsx file, and of every table),
/// which is what makes the hierarchy read without drawing another icon.
const INDENT: [f32; 4] = [0., 12., 24., 44.];

/// Distance from a parent row's start to the left edge of its icon, minus the column row's own
/// tick + gap: tick 2 + gap 8 + chevron 12 + gap 8 = 30, then 2 + 8 = 10 for the column row, so
/// the column's text starts exactly where the parent icon does.
const COLUMN_OFFSET: f32 = 20.;

/// Left padding of a tree row.
///
/// A single-file source's root *is* the file, so its fields sit at depth 1 - a fixed table would
/// put them 8px left of the icon, which is the misalignment this replaces.
fn indent_for(depth: usize, is_column: bool) -> f32 {
  if is_column {
    INDENT[depth.saturating_sub(1).min(3)] + COLUMN_OFFSET
  } else {
    INDENT[depth.min(3)]
  }
}

/// Trailing rail, shared by every row: `[detail][gap][action][scrollbar]`.
///
/// The detail column is right-aligned and fixed width so `1 表`, `5 列` and `VARCHAR` land on
/// one vertical line; the action slot is reserved even on rows without a button, otherwise
/// their detail drifts right of the others - the ragged right edge this replaces (the source
/// count sat 20px left of the table count, types somewhere in between).
const DETAIL_W: f32 = 56.;
const ACTION_W: f32 = 20.;
const TRAIL_GAP: f32 = 8.;

/// Right inset for the overlay scrollbar (`gpui-base` track: 4px inset + 8px thumb + 4px inset).
///
/// `Tree` draws its scrollbar as an `absolute().inset_0()` layer, so the last 16px of every row
/// sit underneath it: the thumb covered the close button and its track swallowed the clicks.
/// Reserving the strip inside the rail - not by narrowing the row - keeps the hover/selection
/// card full width, and the ✕ stays at the same x whether or not the tree happens to overflow.
const SCROLLBAR_W: f32 = 16.;

/// Interaction requests from the tree. Every node request carries `db_id`: several databases
/// are visible at once, so a path alone cannot say which one.
#[derive(Debug, Clone)]
pub enum TreeRequest {
  /// Switch the active source (click the root).
  Activate {
    db_id: String,
  },
  /// Open a node (double-click a table / context-menu open).
  Open {
    db_id: String,
    node: DbNode,
  },
  /// Context-menu "open": only a path; the outer layer resolves it in the tree.
  OpenPath {
    db_id: String,
    path: String,
  },
  CopyPath(String),
  NewQuery {
    db_id: String,
  },
  /// Close a source (and its tabs).
  CloseSource {
    db_id: String,
  },
  /// Open the system "Open File" dialog (toolbar +).
  OpenFile,
  LoadCsv,
}

/// Interaction outlet. Carries `&mut Window`: opening a node creates a view entity, which needs a window.
pub type TreeSink = Rc<dyn Fn(TreeRequest, &mut Window, &mut App)>;

/// Double-click callback for a node.
pub type EntryClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Sidebar tree.
pub struct DbTreeView {
  app: Entity<AppState>,
  tree_state: Entity<gpui_kit::component::tree::TreeState>,
  search: Entity<InputState>,
  /// Open sources, in the order they were opened.
  sources: Vec<SourceTree>,
  /// View id -> (db_id, node copy), for rendering and the context menu.
  index: HashMap<String, (String, DbNode)>,
  /// Number of matches for the current filter; 0 when the query is empty.
  matches: usize,
  /// Locale the search box was built with. Kit's `InputState` exposes a placeholder getter but
  /// no setter, so a language switch rebuilds the box (keeping what the user typed).
  search_locale: Locale,
  sink: Option<TreeSink>,
}

impl DbTreeView {
  /// The search box, subscribed to `InputEvent::Change`.
  fn new_search(locale: Locale, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
    let placeholder = locale.text(Text::SearchPlaceholder);
    let search = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder(placeholder)
        .clean_on_escape()
    });

    // Filtering is pure in-memory work; rebuild on each keystroke, no debounce (as in v1).
    cx.subscribe(&search, |this, _, event, cx| {
      if matches!(event, InputEvent::Change) {
        this.rebuild(true, cx);
      }
    })
    .detach();
    search
  }

  /// Rebuild the search box when the UI language changed, keeping the typed text.
  fn sync_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let locale = self.app.read(cx).locale;
    if locale == self.search_locale {
      return;
    }
    self.search_locale = locale;
    let value = self.search.read(cx).value().to_string();
    let placeholder = locale.text(Text::SearchPlaceholder);
    let search = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder(placeholder)
        .default_value(value)
        .clean_on_escape()
    });
    cx.subscribe(&search, |this, _, event, cx| {
      if matches!(event, InputEvent::Change) {
        this.rebuild(true, cx);
      }
    })
    .detach();
    self.search = search;
  }

  pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let search_locale = app.read(cx).locale;
    let search = Self::new_search(search_locale, window, cx);

    // A language switch changes every render's inputs without touching domain state, so the
    // view repaints on any `AppState` change (design 0006 §5).
    cx.observe(&app, |_, _, cx| cx.notify()).detach();
    let tree_state = cx.new(|cx| gpui_kit::component::tree::TreeState::new(cx));

    Self {
      app,
      tree_state,
      search,
      sources: Vec::new(),
      index: HashMap::new(),
      search_locale,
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

  /// Table count of a source (status bar).
  pub fn table_count(&self, db_id: &str) -> usize {
    self
      .sources
      .iter()
      .find(|source| source.db_id == db_id)
      .map(SourceTree::table_count)
      .unwrap_or(0)
  }

  /// Find a node by its raw id (`TreeNode.path`) inside one source.
  pub fn find(&self, db_id: &str, node_id: &str) -> Option<&DbNode> {
    let source = self.sources.iter().find(|source| source.db_id == db_id)?;
    find_node(&source.roots, node_id).or_else(|| {
      source
        .openable_root
        .as_ref()
        .filter(|node| node.id == node_id)
    })
  }

  /// Load (or refresh) the schema of one source.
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

  /// Remove a source (after its file is closed).
  pub fn remove_source(&mut self, db_id: &str, cx: &mut Context<Self>) {
    self.sources.retain(|source| source.db_id != db_id);
    self.rebuild(true, cx);
  }

  pub fn clear(&mut self, cx: &mut Context<Self>) {
    self.sources.clear();
    self.rebuild(true, cx);
  }

  /// Expand all / collapse all.
  pub fn expand_all(&mut self, cx: &mut Context<Self>) {
    self.rebuild(true, cx);
  }

  pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
    self.rebuild(false, cx);
  }

  fn view_id(db_id: &str, node_id: &str) -> String {
    format!("{db_id}{SEP}{node_id}")
  }

  /// Clipboard value for "copy path": a source row resolves to its location on disk.
  fn copy_path_for_row(&self, db_id: &str, node_id: &str) -> String {
    copy_path_for(&self.sources, db_id, node_id)
  }

  /// Rebuild the `TreeItem` list. With `expand`, roots and schemas are expanded.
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

    // Force expansion while searching: otherwise a matched column hides inside a collapsed row.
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
      detail: None,
      meta: source.meta(),
      children: Vec::new(),
    };
    self
      .index
      .insert(root_id.clone(), (source.db_id.clone(), root));

    let children: Vec<TreeItem> = match &source.openable_root {
      // Single-file source: the root row *is* the file, so its fields hang under this item.
      Some(root) => root
        .children
        .iter()
        .map(|node| self.node_item(&source.db_id, node, expand))
        .collect(),
      None => source
        .roots
        .iter()
        .map(|node| self.node_item(&source.db_id, node, expand))
        .collect(),
    };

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

  // ------------------------------------------------------------------ rendering

  fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let field = theme.sidebar_accent;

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
  }

  fn render_head(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let searching = !self.search.read(cx).value().trim().is_empty();
    let locale = self.app.read(cx).locale;
    let label = if searching {
      locale.match_count(self.matches)
    } else {
      locale.source_count(self.sources.len())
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
          .tooltip(locale.text(Text::ExpandAll))
          .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
      )
      .child(
        Button::new("tree-collapse")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::ChevronsDownUp).xsmall())
          .tooltip(locale.text(Text::CollapseAll))
          .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
      )
  }

  fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let sink = self.sink.clone();
    let locale = self.app.read(cx).locale;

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
          .child(locale.text(Text::NoSourceYet)),
      )
      .child(
        Button::new("tree-empty-open")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::Plus).xsmall())
          .label(locale.text(Text::OpenFile))
          .on_click(cx.listener(move |_, _, window, cx| {
            emit(&sink, TreeRequest::OpenFile, window, cx);
          })),
      )
  }

  /// Render one tree node.
  ///
  /// Only borrows `&App`: the call site is inside `Tree`'s render closure, which already holds
  /// `&mut App`.
  fn render_item(&self, node_id: &str, entry: &TreeEntry, selected: bool, cx: &App) -> ListItem {
    let theme = cx.theme();
    let ink = theme.sidebar_foreground;
    let muted = ink.opacity(0.55);
    let brass = theme.sidebar_primary;

    let Some((db_id, node)) = self.index.get(node_id) else {
      return ListItem::new(node_id.to_string());
    };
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

    // Double-click opens: table / view / file / schema. The root of a single-file source is
    // itself a table and is also clickable; other roots and columns are not.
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

    // Clicking a root switches the source; Kit handles fold/unfold and selection.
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
      .pl(px(indent_for(entry.depth(), is_column)));

    // Detail: the active source's root row carries a 2x16 brass tick. Every row reserves the
    // 2px (columns included) so switching sources never shifts the tree sideways.
    row = row.child(
      div()
        .w(px(2.))
        .h(px(16.))
        .rounded(px(1.))
        .when(is_source && is_active, |this| this.bg(brass)),
    );

    if !is_column {
      // We draw the chevron ourselves: gpui-base only exposes entry state, not the visuals.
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

    // One trailing rail for every row: detail column, then the action slot. The detail is the
    // source's table count, a table's column count, or a column's type; schemas and folders
    // leave it empty but still occupy the width, so the rail never moves between rows.
    let locale = self.app.read(cx).locale;
    let detail = if is_source {
      node.meta.map(|meta| meta.text(locale)).unwrap_or_default()
    } else if is_column {
      node.detail.clone().unwrap_or_default()
    } else {
      match node.kind {
        NodeKind::Table | NodeKind::View | NodeKind::File(_) => {
          locale.count_columns(node.children.len())
        }
        _ => String::new(),
      }
    };

    let mut trail = gpui_kit::component::h_flex()
      .flex_none()
      .gap(px(TRAIL_GAP))
      .pr(px(SCROLLBAR_W))
      .items_center()
      .child(
        div()
          .flex_none()
          .w(px(DETAIL_W))
          .truncate()
          .text_right()
          .text_size(px(10.5))
          .text_color(muted)
          .child(SharedString::from(detail)),
      );

    trail = trail.child(if is_source {
      let close_id = db_id.clone();
      let sink = self.sink.clone();
      Button::new(SharedString::from(format!("close-source-{db_id}")))
        .ghost()
        .xsmall()
        .icon(Icon::new(IconName::X).xsmall())
        .tooltip(locale.text(Text::CloseSourceWithTabs))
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
        })
        .into_any_element()
    } else {
      div().flex_none().w(px(ACTION_W)).into_any_element()
    });

    row = row.child(trail);

    // Selection is drawn in-house: `ListItem.selected` uses Kit's list_active / accent, which
    // reads cold (light blue-grey) in some themes and clashes with the "white card" language.
    // Only click and hover come from Kit; selection is a white surface plus a hairline border.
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
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    // Read colours into values (`Hsla` is `Copy`): holding `&Theme` would block the mutable
    // borrow `render_empty(cx)` needs below.
    let paper = cx.theme().sidebar;
    let view = cx.entity();
    let sink = self.sink.clone();
    self.sync_locale(window, cx);
    let app_for_menu = self.app.clone();

    let body = if self.sources.is_empty() {
      self.render_empty(cx).into_any_element()
    } else {
      let view_for_render = view.clone();
      let view_for_menu = view.clone();
      div()
        .flex_1()
        .min_h_0()
        .child(
          Tree::new(
            &self.tree_state,
            move |_ix, entry, selected, _window, cx| {
              view_for_render
                .read(cx)
                .render_item(&entry.item().id, entry, selected, &*cx)
            },
          )
          .context_menu(move |_ix, entry, menu, _window, cx| {
            let locale = app_for_menu.read(cx).locale;
            let raw = entry.item().id.to_string();
            let (db_id, node_id) = raw
              .split_once(SEP)
              .map(|(db, node)| (db.to_string(), node.to_string()))
              .unwrap_or((raw.clone(), String::new()));
            let is_source = node_id.is_empty();
            let sink_for_menu = sink.clone();
            // Source rows carry only `db_id`; the view resolves their real location.
            let copy_path = view_for_menu.read(cx).copy_path_for_row(&db_id, &node_id);

            let menu = menu
              .item(PopupMenuItem::new(locale.text(Text::CopyPath)).on_click({
                move |_, _, cx: &mut App| {
                  cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copy_path.clone()));
                }
              }))
              .when(!is_source, |this| {
                this.item(PopupMenuItem::new(locale.text(Text::Open)).on_click({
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
              .item(PopupMenuItem::new(locale.text(Text::NewQuery)).on_click({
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
              .item(PopupMenuItem::new(locale.text(Text::ImportCsv)).on_click({
                let sink = sink_for_menu.clone();
                move |_, window, cx: &mut App| emit(&sink, TreeRequest::LoadCsv, window, cx)
              }));

            if is_source {
              let db_id = db_id.clone();
              let sink = sink_for_menu.clone();
              menu
                .separator()
                .item(PopupMenuItem::new(locale.text(Text::CloseSource)).on_click(
                  move |_, window, cx: &mut App| {
                    emit(
                      &sink,
                      TreeRequest::CloseSource {
                        db_id: db_id.clone(),
                      },
                      window,
                      cx,
                    );
                  },
                ))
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

/// Guess the root icon from the file extension: `.duckdb` is a database, others are single-file tables.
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

/// Let the outer layer know whether a node can be opened (context-menu "open").
pub fn is_openable(node: &DbNode) -> bool {
  node.kind.is_openable()
}

/// Map a tab kind to a tree node kind so the two places do not repeat the same match.
pub fn tab_kind_for(node: &DbNode) -> TabKind {
  match node.kind {
    NodeKind::Schema => TabKind::Schema,
    _ => TabKind::Table,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Field text must start on the parent icon's left edge in every source shape.
  ///
  /// A normal row's icon starts at `indent + 30` (tick 2 + gap 8 + chevron 12 + gap 8); a column
  /// row's text starts at `indent + 10` (tick 2 + gap 8). The three cases are: single-file source
  /// (file root at depth 0, fields at 1), top-level file in a folder (depth 2), table in a
  /// database (depth 3).
  #[test]
  fn column_text_aligns_with_the_parent_icon() {
    for depth in 1..=3 {
      let parent_icon = indent_for(depth - 1, false) + 30.;
      let column_text = indent_for(depth, true) + 10.;
      assert_eq!(
        column_text, parent_icon,
        "depth {depth} 的字段文字与父级图标没有对齐"
      );
    }
  }

  #[test]
  fn non_column_rows_step_by_twelve() {
    assert_eq!(indent_for(0, false), 0.);
    assert_eq!(indent_for(1, false), 12.);
    assert_eq!(indent_for(2, false), 24.);
  }
}
