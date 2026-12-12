//! Database tree (v2): one tree holds every data source.
//!
//! Structurally different from v1: sources are no longer a list above the tree - they are the
//! tree roots. "Switch source" and "expand a database" become the same gesture, and one search
//! covers file names, schemas, tables and columns. See `docs/design/sidebar.html`.
//!
//! Since design 0008 the panel has two lists behind a segment at the top: the source tree and
//! the SQL execution history. They share the 272-520 px column, the search box and the row
//! language (2 x 18 brass tick for "this is the one in the workspace", hairlines instead of
//! cards), so the sidebar reads as one tool window with two pages, not two widgets stacked.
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
//!    new query and close-source. History rows follow the same split: click loads the
//!    statement into the editor, double-click runs it.

use std::collections::HashMap;
use std::rc::Rc;

use app_service::Text;
use app_service::history::{HISTORY_LIMIT, count_matches, matches};
use app_service::i18n::Locale;
use datasource::types::TreeNode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tree::{Tree, TreeEntry, TreeItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
  ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
  div, px,
};

use crate::format::{format_elapsed, history_clock, history_day_label};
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

/// Which of the sidebar's two lists is showing (design 0008).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SidebarPanel {
  #[default]
  Sources,
  History,
}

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
  /// Switch the sidebar between the source tree and the execution history.
  SetPanel(SidebarPanel),
  /// Show one history statement in full, without touching the editor (single click). `top` is
  /// the row's own top edge in window coordinates, so the card can line up with the row the
  /// pointer is on rather than with a fixed offset.
  Preview {
    entry: app_service::HistoryEntry,
    top: f32,
  },
  /// Load a history statement into the active query tab (double click).
  FillSql(String),
  /// Open the "clear every record" confirmation.
  ClearHistory,
  /// Write the whole history to `folio_history_<stamp>.sql` beside the app.
  ExportHistory,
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
  /// Panel the search box was built for: the placeholder is panel-specific (`搜索数据源和表` /
  /// `搜索执行过的 SQL`), so switching panels rebuilds the box the same way a language switch does.
  search_panel: SidebarPanel,
  /// Which list is showing. UI-local (not persisted): it is a view choice, not configuration.
  panel: SidebarPanel,
  /// `at_ms` of the row whose preview card is open right now, if any. The root owns the card
  /// and pushes this down, because the tick has to sit on the row the card belongs to.
  previewed: Option<i64>,
  sink: Option<TreeSink>,
}

impl DbTreeView {
  /// The search box, subscribed to `InputEvent::Change`.
  fn new_search(
    locale: Locale,
    panel: SidebarPanel,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Entity<InputState> {
    let placeholder = search_placeholder(locale, panel);
    let search = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder(placeholder)
        .clean_on_escape()
    });

    // Filtering is pure in-memory work; rebuild on each keystroke, no debounce (as in v1).
    // The tree rebuild is skipped while the history page is showing: the filter there is a
    // `retain` during render, and rebuilding 500 tree items per keystroke would be wasted work.
    cx.subscribe(&search, |this, _, event, cx| {
      if matches!(event, InputEvent::Change) {
        if this.panel == SidebarPanel::Sources {
          this.rebuild(true, cx);
        } else {
          cx.notify();
        }
      }
    })
    .detach();
    search
  }

  /// Rebuild the search box when the UI language or the panel changed, keeping the typed text.
  ///
  /// `InputState` has no placeholder setter (design 0006 §5), so this is a rebuild rather than
  /// an update. The text carries over: a filter typed for the tree is still a filter for the
  /// history, and clearing it behind the user's back would look like a lost keystroke.
  fn sync_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let locale = self.app.read(cx).locale;
    if locale == self.search_locale && self.panel == self.search_panel {
      return;
    }
    self.search_locale = locale;
    self.search_panel = self.panel;
    let value = self.search.read(cx).value().to_string();
    self.search = Self::new_search(locale, self.panel, window, cx);
    if !value.is_empty() {
      self
        .search
        .update(cx, |search, cx| search.set_value(value, window, cx));
    }
  }

  /// Switch lists (the segment at the top of the sidebar).
  pub fn set_panel(&mut self, panel: SidebarPanel, window: &mut Window, cx: &mut Context<Self>) {
    if self.panel == panel {
      return;
    }
    self.panel = panel;
    self.sync_search(window, cx);
    cx.notify();
  }

  pub fn panel(&self) -> SidebarPanel {
    self.panel
  }

  pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let search_locale = app.read(cx).locale;
    let panel = SidebarPanel::Sources;
    let search = Self::new_search(search_locale, panel, window, cx);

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
      search_panel: panel,
      panel,
      matches: 0,
      previewed: None,
      sink: None,
    }
  }

  pub fn set_sink(&mut self, sink: TreeSink) {
    self.sink = Some(sink);
  }

  /// Which row (by `at_ms`) is showing its preview card; `None` clears the mark.
  pub fn set_previewed(&mut self, at_ms: Option<i64>, cx: &mut Context<Self>) {
    if self.previewed != at_ms {
      self.previewed = at_ms;
      cx.notify();
    }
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
    let hint = theme.sidebar_foreground.opacity(0.55);
    let border = theme.sidebar_border;

    let label = match self.panel {
      SidebarPanel::Sources if searching => locale.match_count(self.matches),
      SidebarPanel::Sources => locale.source_count(self.sources.len()),
      SidebarPanel::History => {
        let query = self.search.read(cx).value().to_string();
        let count = count_matches(&self.app.read(cx).history, &query);
        if searching {
          locale.match_count(count)
        } else {
          // The cap rides in the head: the oldest entry drops silently when it is reached, and
          // a number on screen is what keeps that from looking like data loss.
          locale.history_count(count, HISTORY_LIMIT)
        }
      }
    };

    let mut row = gpui_kit::component::h_flex()
      .flex_none()
      .h(px(28.))
      .px_3()
      .gap_1()
      .items_center()
      .border_b_1()
      .border_color(border)
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_size(px(10.5))
          .text_color(hint)
          .child(SharedString::from(label)),
      );

    // Expand / collapse only mean something for the tree.
    if self.panel == SidebarPanel::Sources {
      row = row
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
        );
    } else {
      // History-level actions. Per-row actions stay out: a 272 px row cannot carry a menu
      // button without eating the SQL, and the two gestures already cover "look" and "load".
      let sink = self.sink.clone();
      row = row.child(
        Button::new("history-more")
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::Ellipsis).xsmall())
          .dropdown_menu(move |menu, _, _| {
            let clear = sink.clone();
            let export = sink.clone();
            menu
              .item(
                PopupMenuItem::new(locale.text(Text::ClearHistory)).on_click(
                  move |_, window, cx: &mut App| {
                    emit(&clear, TreeRequest::ClearHistory, window, cx);
                  },
                ),
              )
              .item(PopupMenuItem::new(locale.text(Text::ExportSql)).on_click(
                move |_, window, cx: &mut App| {
                  emit(&export, TreeRequest::ExportHistory, window, cx);
                },
              ))
          }),
      );
    }
    row
  }

  /// `数据源 | 历史` segment (design 0008).
  ///
  /// A segmented control rather than a second tab strip: the sidebar is a tool window, and a
  /// strip under the main tabs would read as a third level of tabs.
  fn render_segment(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let accent = cx.theme().sidebar_accent;
    let panel = self.panel;

    div().flex_none().px_3().pb_2().child(
      div()
        .flex()
        .flex_row()
        .gap(px(2.))
        .h(px(28.))
        .px(px(2.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(accent)
        .child(self.segment_button(
          SidebarPanel::Sources,
          Text::Sources,
          IconName::Database,
          panel == SidebarPanel::Sources,
          cx,
        ))
        .child(self.segment_button(
          SidebarPanel::History,
          Text::History,
          IconName::Clock,
          panel == SidebarPanel::History,
          cx,
        )),
    )
  }

  /// One half of the segment. The active side is a paper card with a hairline, the same
  /// "selected = surface" language the tree's rows use for the active source.
  fn segment_button(
    &self,
    panel: SidebarPanel,
    label: Text,
    icon: IconName,
    selected: bool,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let theme = cx.theme();
    let ink = theme.sidebar_foreground;
    let line = theme.sidebar_border;
    let paper = theme.background;
    let brass = theme.sidebar_primary;
    let locale = self.app.read(cx).locale;

    div()
      .id(match panel {
        SidebarPanel::Sources => "sidebar-segment-sources",
        SidebarPanel::History => "sidebar-segment-history",
      })
      .flex_1()
      .h(px(24.))
      .flex()
      .items_center()
      .justify_center()
      .gap(px(5.))
      .rounded(px(4.))
      .text_size(px(11.5))
      .font_weight(gpui_kit::FontWeight::MEDIUM)
      .text_color(if selected { ink } else { ink.opacity(0.6) })
      .when(selected, |this| {
        this.bg(paper).border_1().border_color(line)
      })
      .child(
        Icon::new(icon)
          .xsmall()
          .text_color(if selected { brass } else { ink.opacity(0.45) }),
      )
      .child(div().child(locale.text(label)))
      .on_click(cx.listener(move |this, _, window, cx| {
        this.set_panel(panel, window, cx);
      }))
  }

  /// History page: day headers plus 44 px two-line rows (design 0008).
  ///
  /// Returns `AnyElement` because the empty and non-empty cases are different element trees.
  fn render_history(&self, cx: &mut Context<Self>) -> AnyElement {
    let locale = self.app.read(cx).locale;
    let theme = cx.theme();
    let ink = theme.sidebar_foreground;
    let muted = ink.opacity(0.55);
    let brass = theme.sidebar_primary;
    let danger = theme.danger;
    let hover = theme.sidebar_accent;
    let mono = theme.mono_font_family.clone();

    let query = self.search.read(cx).value().to_string();
    let now_ms = now_millis();

    // The row that matches the active tab's text is the one "in the editor"; only the newest
    // such row gets the tick, otherwise re-running the same statement would light up the list.
    let active_sql = self
      .app
      .read(cx)
      .tabs
      .active()
      .map(|tab| tab.sql.trim().to_string())
      .unwrap_or_default();

    // Pre-compute the rows so the `AppState` borrow ends before any listener is built
    // (`cx.listener` needs `&mut Context`, which cannot coexist with `app.read`).
    let mut rows: Vec<HistoryRow> = Vec::new();
    let mut marked = false;
    for entry in self
      .app
      .read(cx)
      .history
      .iter()
      .filter(|entry| matches(entry, &query))
    {
      let loaded = !marked && !active_sql.is_empty() && entry.sql.trim() == active_sql;
      marked |= loaded;
      rows.push(HistoryRow {
        entry: entry.clone(),
        text: collapse_sql(&entry.sql),
        clock: history_clock(entry.at_ms),
        elapsed: format_elapsed(std::time::Duration::from_millis(entry.elapsed_ms)),
        rows: locale.history_rows(entry.rows),
        ok: entry.ok,
        at_ms: entry.at_ms,
        loaded,
      });
    }

    if rows.is_empty() {
      // "Nothing ran yet" is wrong while a filter is active: the list has entries, they just
      // do not match. The head already counts them, so the body states the zero.
      let empty_label = if query.trim().is_empty() {
        SharedString::from(locale.text(Text::NoHistoryYet))
      } else {
        SharedString::from(locale.match_count(0))
      };
      return gpui_kit::component::v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap_2()
        .pb_10()
        .child(
          Icon::new(IconName::Clock)
            .small()
            .text_color(ink.opacity(0.3)),
        )
        .child(
          div()
            .text_size(px(11.5))
            .text_color(ink.opacity(0.6))
            .child(empty_label),
        )
        .into_any_element();
    }

    // `.id` first: `overflow_y_scroll` lives on `StatefulInteractiveElement`, which `Div` only
    // implements once it has an id (the same shape the notification list uses).
    let mut list = gpui_kit::component::v_flex()
      .id("history-list")
      .flex_1()
      .min_h_0()
      .overflow_y_scroll()
      .pb(px(6.));
    let mut last_day = String::new();

    // Window-space top of each row, filled at prepaint. A click then reports where its own row
    // sits, which is what the preview card aligns to - the rows are inside a scroller with
    // variable-height day headers, so the position cannot be derived from the index.
    let tops = std::rc::Rc::new(std::cell::RefCell::new(vec![0f32; rows.len()]));

    for (index, row) in rows.into_iter().enumerate() {
      let day = history_day_label(row.at_ms, now_ms, locale);
      if day != last_day {
        last_day = day.clone();
        list = list.child(
          div()
            .pt(px(8.))
            .pb(px(4.))
            .px_3()
            .text_size(px(10.))
            .font_family(mono.clone())
            .text_color(muted)
            .child(SharedString::from(day)),
        );
      }

      let for_preview = row.entry.clone();
      let for_fill = row.entry.sql.clone();
      let sink = self.sink.clone();
      let tops_for_click = tops.clone();
      // One mark, two states: the row whose text is in the editor, and the row whose preview is
      // open. Both mean "this is the row you are looking at", and only one preview exists at a
      // time, so they share the brass tick rather than inventing a second mark.
      let ticked = row.loaded || self.previewed == Some(row.at_ms);

      let mut meta = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.))
        .text_size(px(10.))
        .font_family(mono.clone())
        .text_color(muted)
        .child(div().child(SharedString::from(row.clock)))
        .child(div().w(px(2.)).h(px(2.)).rounded(px(1.)).bg(muted))
        .child(div().child(SharedString::from(row.elapsed)));

      // A failure says the word; the red is only what makes it visible in a column of grey.
      meta = if row.ok {
        meta
          .child(div().w(px(2.)).h(px(2.)).rounded(px(1.)).bg(muted))
          .child(div().child(SharedString::from(row.rows)))
      } else {
        meta
          .child(div().w(px(2.)).h(px(2.)).rounded(px(1.)).bg(muted))
          .child(div().text_color(danger).child(locale.text(Text::Failed)))
      };

      list = list.child(
        // One wrapper per row only to observe where the row landed; it adds no styling.
        div()
          .flex_none()
          .on_children_prepainted({
            let tops = tops.clone();
            move |bounds, _, _| {
              if let (Some(bounds), Some(slot)) = (bounds.first(), tops.borrow_mut().get_mut(index))
              {
                *slot = bounds.origin.y.into();
              }
            }
          })
          .child(
            div()
              .id(SharedString::from(format!("history-row-{index}")))
              .relative()
              .flex_none()
              .h(px(44.))
              .mx(px(4.))
              .px_3()
              // No vertical padding: 44 px is exactly the two line boxes plus their gap, and
              // `justify_center` inside a padded box clips both lines by ~3 px (the first line loses
              // its top half) - the row looked like it was scrolled behind the header.
              .py_0()
              .flex()
              .flex_col()
              .justify_center()
              .gap(px(3.))
              .rounded(px(5.))
              .hover(move |this| this.bg(hover))
              .when(ticked, |this| {
                this.child(
                  div()
                    .absolute()
                    .left(px(3.))
                    .top(px(13.))
                    .w(px(2.))
                    .h(px(18.))
                    .rounded(px(1.))
                    .bg(brass),
                )
              })
              .child(
                div()
                  .truncate()
                  .text_size(px(11.5))
                  .font_family(mono.clone())
                  .text_color(if row.loaded { ink } else { ink.opacity(0.86) })
                  .child(SharedString::from(row.text)),
              )
              .child(meta)
              .on_mouse_down(gpui_kit::MouseButton::Left, move |event, window, cx| {
                let request = if event.click_count >= 2 {
                  TreeRequest::FillSql(for_fill.clone())
                } else {
                  TreeRequest::Preview {
                    entry: for_preview.clone(),
                    top: tops_for_click
                      .borrow()
                      .get(index)
                      .copied()
                      .unwrap_or_default(),
                  }
                };
                emit(&sink, request, window, cx);
              }),
          ),
      );
    }

    list.into_any_element()
  }

  /// Footer rail of the history page: the two gestures, in the same monospace the rows use.
  fn render_history_foot(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let ink = cx.theme().sidebar_foreground;
    let border = cx.theme().sidebar_border;
    let mono = cx.theme().mono_font_family.clone();
    let locale = self.app.read(cx).locale;

    gpui_kit::component::h_flex()
      .flex_none()
      .h(px(26.))
      .px_3()
      .items_center()
      .border_t_1()
      .border_color(border)
      .child(
        div()
          .text_size(px(10.))
          .font_family(mono)
          .text_color(ink.opacity(0.5))
          .child(locale.text(Text::HistoryHint)),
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
    self.sync_search(window, cx);
    let app_for_menu = self.app.clone();

    let body = match self.panel {
      SidebarPanel::History => self.render_history(cx),
      SidebarPanel::Sources if self.sources.is_empty() => self.render_empty(cx).into_any_element(),
      SidebarPanel::Sources => {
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
      }
    };

    let mut root = gpui_kit::component::v_flex()
      .size_full()
      .min_h_0()
      .bg(paper)
      .child(self.render_toolbar(cx))
      .child(self.render_segment(cx))
      .child(self.render_head(cx))
      .child(body);

    if self.panel == SidebarPanel::History {
      root = root.child(self.render_history_foot(cx));
    }
    root
  }
}

/// One history row, flattened for rendering.
///
/// Strings are preformatted here (clock, elapsed, row count) so the row builder never needs to
/// touch `AppState` or the locale again - which is what lets the listeners take `&mut Context`.
struct HistoryRow {
  /// The whole record: single click hands it to the preview card, which shows the SQL in full.
  entry: app_service::HistoryEntry,
  /// The SQL on one line: newlines and runs of spaces collapse, because the row is 44 px tall.
  text: String,
  clock: String,
  elapsed: String,
  rows: String,
  ok: bool,
  at_ms: i64,
  loaded: bool,
}

/// Placeholder for the search box, per panel: the same box filters two different things.
fn search_placeholder(locale: Locale, panel: SidebarPanel) -> &'static str {
  match panel {
    SidebarPanel::Sources => locale.text(Text::SearchPlaceholder),
    SidebarPanel::History => locale.text(Text::SearchHistory),
  }
}

/// First 44 px line of a statement: whitespace runs become one space.
fn collapse_sql(sql: &str) -> String {
  sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn now_millis() -> i64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|elapsed| elapsed.as_millis() as i64)
    .unwrap_or(0)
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
