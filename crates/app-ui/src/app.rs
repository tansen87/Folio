//! Root view (P1-3 / P2-6): TitleBar + Sidebar + tab bar + Content + StatusBar.
//!
//! Skeleton of `Home.tsx` + `Layout.tsx` + `sidebar/index.tsx` +
//! `components/PageTabs.tsx` before the migration, plus the v3 shell redesign
//! (`docs/design/0002_titlebar.html`):
//!
//! ```text
//! ┌──────────────────────────────────────────────────────────────┐
//! │ TitleBar: Folio · 打开 / 新建 / 导入 ········ theme           │
//! ├──────────────┬───────────────────────────────────────────────┤
//! │ Sidebar      │ TabBar: table / query tabs                    │
//! │ (source tree)├───────────────────────────────────────────────┤
//! │              │ Content (current tab view)                    │
//! ├──────────────┴───────────────────────────────────────────────┤
//! │ StatusBar: source / rows / elapsed                           │
//! └──────────────────────────────────────────────────────────────┘
//! ```
//!
//! **Global actions live in the title bar**: the old 36 px icon rail (open file /
//! open folder / new query / import CSV) and the duplicate "open" button in the
//! sidebar are gone; theme has one entry (title bar right) instead of two.
//! The title bar is drawn here (36 px) so the window control cells can be the
//! 44×36, flush-right cluster in `docs/design/0003_titlebar_menu.html`; the
//! window must still be created with `TitleBar::window_options()` so the
//! caption stays transparent and the app owns the drag region.
//!
//! **Tab content dispatch**: `tabs.tabs` is the single source of truth (order,
//! active item, query text all live there); here we only maintain the
//! `tab id -> Entity` map. Closing or reordering tabs thus only touches `TabManager`,
//! while view entities are created on demand and dropped with their tab.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use app_service::Text;
use app_service::dialect::DialectPayload;
use app_service::i18n::{LanguagePreference, Locale};
use app_service::settings::{SessionTab, SessionTabKind, SettingsService, ThemePreference};
use app_service::update::running_version;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
  IntoElement, MouseButton, ParentElement as _, PathPromptOptions, Pixels, Render, SharedString,
  StatefulInteractiveElement as _, Styled as _, Subscription, Window, WindowControlArea, div, px,
  white,
};

use crate::dialogs::load_csv::{LoadCsvDialog, open_load_csv};
use crate::state::{
  AppState, Notice, NoticeBody, NoticeLevel, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, SchemaMap,
  StatusLine, TabKind, TabTitle, fit_sidebar_width,
};
use crate::theme;
use crate::tree_data::{DbNode, NodeKind};
use crate::update_panel::{UpdatePanel, UpdatePhase};
use crate::views::database_tree::{DbTreeView, TreeRequest};
use crate::views::query_view::QueryView;
use crate::views::table_view::TableView;

/// Content view of a tab.
///
/// The two view types differ, so `AnyView` lets them share one map; concrete
/// type-specific work happens at creation (see `open_node` / `open_query_tab`),
/// and render time only clones.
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

/// Payload for tab dragging (P2-6).
///
/// Carries only the id and label: the source index may be stale when a drag
/// starts (the user can still trigger "new query" mid-drag), and the drop site
/// doesn't need it either-the reorder request only cares about the target
/// position, which the receiver decides.
#[derive(Clone)]
struct TabDrag {
  id: String,
  label: SharedString,
}

/// Drag preview that follows the pointer.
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

/// Root view.
pub struct AppRoot {
  app: Entity<AppState>,
  tree: Entity<DbTreeView>,
  /// Tab id -> view entity.
  views: HashMap<String, TabView>,
  /// State of the CSV import dialog. Persistent; reopening keeps the last input.
  load_csv: Entity<LoadCsvDialog>,
  /// Restored tabs that haven't fetched data yet. Only the active one is queried at
  /// startup; the rest wait until opened-otherwise startup runs N SQL queries at once
  /// and the window waits on the slowest one before it's usable.
  pending_refresh: HashSet<String>,
  /// Observable subscription on `AppState`. Kept so the status bar repaints on state
  /// changes; dropping it cancels the subscription, so keep it even if unused.
  _status: Subscription,
  /// Subscription that flushes the session on quit / close. Also must be held; drop cancels it.
  _quit_guard: Subscription,
  _window_guard: Subscription,
  /// Notice ids currently shown as toasts at the bottom centre (oldest first, max 3).
  toasts: Vec<u64>,
  /// Highest notice id already turned into a toast.
  seen_notice_id: u64,
  /// Whether the notification centre panel is open.
  notice_panel_open: bool,
  /// Software update panel (design 0007). Owns the seven phases and the open flag; the
  /// title bar only renders the trigger and the surface.
  update: Entity<UpdatePanel>,
  /// Repaint the title bar (badge, tooltip, open state) when the panel changes.
  _update_guard: Subscription,
  /// Tab under the pointer, or `None`. Drives the hover background and reveals the close
  /// button (design 0004: the ✕ is quiet until you point at it). A plain field rather than
  /// `group_hover`, whose behaviour on hand-drawn rows has no test coverage in Kit 0.11.
  hovered_tab: Option<String>,
  /// One history record shown in a floating card (design 0008: single click = view).
  history_preview: Option<app_service::HistoryEntry>,
  /// Top edge of the history row the preview belongs to, in window coordinates. The card opens
  /// level with that row, so the two read as one pair instead of the card floating at a
  /// fixed offset.
  history_preview_top: Pixels,
  /// Whether the "clear every recorded run?" confirmation is open.
  confirm_clear_history: bool,
  /// A short "SQL copied" pill at the bottom: 1.5 s, then it removes itself.
  ///
  /// Deliberately not a notice: the bell panel is the record of things that happened *outside*
  /// the current view, and "you pressed copy" is not one of them.
  copied_sql: bool,
  /// Root focus handle: a transient surface takes focus so Escape reaches `DismissOverlay`
  /// (key actions are dispatched along the focus chain, and a click on a history row leaves
  /// nothing focused).
  focus: gpui_kit::FocusHandle,
}

impl AppRoot {
  pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let app = cx.new(AppState::new);
    Self::from_state(app, window, cx)
  }

  /// Switch the UI language (title-bar menu; also the entry the switch tests use).
  pub fn set_language(&mut self, preference: LanguagePreference, cx: &mut Context<Self>) {
    self
      .app
      .update(cx, |state, cx| state.set_language(preference, cx));
  }

  /// The resolved language of this window.
  pub fn locale(&self, cx: &App) -> Locale {
    self.app.read(cx).locale
  }

  /// The update panel entity.
  ///
  /// The title bar renders the trigger and the surface; tests drive the phases through this
  /// handle instead of going to the network.
  pub fn update_panel(&self) -> Entity<UpdatePanel> {
    self.update.clone()
  }

  /// Same, with the settings file chosen by the caller.
  ///
  /// Headless tests use a temp file so they never read the developer's own configuration
  /// (which decides the startup language and the restored session).
  pub fn with_settings(
    settings_service: SettingsService,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let app = cx.new(|cx| AppState::with_settings_service(settings_service, cx));
    Self::from_state(app, window, cx)
  }

  /// Everything after the state exists: theme, tree, the rest of the chrome.
  ///
  /// Split out so `new` (history beside the exe) and `with_settings` (history in the test's own
  /// folder) share one wiring path instead of duplicating it.
  fn from_state(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    // Apply the saved theme preference once at startup.
    let preference = app.read(cx).settings.theme;
    theme::apply(preference, Some(window), cx);

    let tree = cx.new(|cx| DbTreeView::new(app.clone(), window, cx));

    // Wire tree interactions back to the root. The v2 tree holds all sources, so
    // each request carries a db_id; root clicks (Activate) only switch source, no re-query.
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
            TreeRequest::SetPanel(panel) => {
              let tree = root.tree.clone();
              tree.update(cx, |tree, cx| tree.set_panel(panel, window, cx));
            }
            TreeRequest::FillSql(sql) => root.fill_query(&sql, window, cx),
            TreeRequest::Preview { entry, top } => {
              root.open_history_preview(entry, px(top), window, cx);
            }
            TreeRequest::ClearHistory => {
              root.confirm_clear_history = true;
              window.focus(&root.focus, cx);
              cx.notify();
            }
            TreeRequest::ExportHistory => root.export_history(cx),
          });
        }
      }));
    });

    let locale = app.read(cx).locale;
    let load_csv = cx.new(|cx| LoadCsvDialog::new(locale, window, cx));

    // The update panel owns its phase; the root repaints when it changes so the badge and
    // the open surface stay in sync (the panel only notifies itself otherwise).
    let update = cx.new(|cx| UpdatePanel::new(app.clone(), cx));
    // Started here rather than in `new`: the periodic task needs a registered entity.
    update.update(cx, |panel, cx| panel.start_auto_loop(cx));
    let update_guard = cx.observe(&update, |_, _, cx| cx.notify());

    // Repaint the status bar when AppState changes, and turn each new notice into a toast.
    //
    // The toast lives here rather than in `push_notification`: the app needs it at the bottom
    // centre and, after it disappears, the entry must still be waiting in the bell panel.
    let status = cx.observe(&app, |root, app, cx| {
      let latest = app.read(cx).latest_notice_id();
      if latest > root.seen_notice_id {
        root.seen_notice_id = latest;
        root.toasts.push(latest);
        if root.toasts.len() > 3 {
          root.toasts.remove(0);
        }
        let id = latest;
        cx.spawn(async move |this, cx| {
          cx.background_executor().timer(Duration::from_secs(5)).await;
          let _ = this.update(cx, |root, cx| {
            root.toasts.retain(|toast| *toast != id);
            cx.notify();
          });
        })
        .detach();
      }
      cx.notify();
    });

    // Flush the session once before quit / close: tab SQL lives only in memory
    // while editing, so event-driven persistence misses the last edit.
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
      toasts: Vec::new(),
      seen_notice_id: 0,
      notice_panel_open: false,
      update,
      _update_guard: update_guard,
      hovered_tab: None,
      history_preview: None,
      history_preview_top: px(112.),
      confirm_clear_history: false,
      copied_sql: false,
      focus: cx.focus_handle(),
    };

    // Must come after both `views` / `tree` are in place: restore creates tab entities and loads the tree.
    root.restore_session(window, cx);
    root
  }

  // ------------------------------------------------------------ session restore

  /// Restore the last session: reopen sources, then rebuild tabs in their original order.
  ///
  /// Failure policy:
  /// - File gone -> drop it from the session and skip silently, no per-item "open failed" popups;
  /// - Table deleted / SQL references missing objects -> still rebuild the tab, which reports the error on query.
  ///
  /// Restore only "configuration", never query results: results are one-off, and re-querying
  /// after restart is cheaper and avoids stuffing hundreds of thousands of rows into settings.
  fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let mut session = self.app.read(cx).settings.session.clone().normalized();
    let missing = session.retain_existing();
    if !missing.is_empty() {
      log::info!("上次会话有 {} 个数据源已不存在, 已跳过", missing.len());
      // Write to disk directly instead of via `persist_session`: at that moment
      // `db_list` is still empty, so snapshotting back would also wipe the remaining valid sources.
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
      "恢复上次会话: {} 个数据源、{} 个标签",
      session.sources.len(),
      session.tabs.len()
    );

    let mut source_ids: Vec<String> = Vec::with_capacity(session.sources.len());
    for payload in &session.sources {
      // `persist = false`: these sources are already in the settings file, no need to rewrite.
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
        // `normalized()` already drops such tabs; this is just a guard to keep indices aligned.
        tab_ids.push(None);
        continue;
      };

      let tab_id = match tab.kind {
        SessionTabKind::Table => self.restore_table_tab(&db_id, tab, window, cx),
        SessionTabKind::Query => self.restore_query_tab(&db_id, tab, window, cx),
      };

      // Mark all as "pending fetch" first, including the active one: the following
      // `select_tab` removes the active tab from the set and queries it once, leaving the rest for the first open.
      self.pending_refresh.insert(tab_id.clone());
      tab_ids.push(Some(tab_id));
    }

    // Active item is left to `select_tab`: it also queries the active "pending refresh" tab.
    // If the session recorded no active item, fall back to the current tab left by `open_table` / `open_query`.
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
    // `target` ending in `.*` is what marks a schema tab; the suffix is UI text and must not be
    // read back from the session file.
    let title = if tab.target.ends_with(".*") {
      TabTitle::Schema(tab.display_name.clone())
    } else {
      TabTitle::Name(tab.display_name.clone())
    };
    let tab_id = app.update(cx, |state, cx| {
      let id = state
        .tabs
        .open_table(db_id, &tab.target, tab.schema.as_deref(), title);
      cx.notify();
      id
    });

    // The same table may already be open in another tab (`open_table` dedups); reuse that view.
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
      // Titles are regenerated from the tab order, so a restored query tab needs no extra
      // bookkeeping here (`SessionTab::display_name` is empty for query tabs by design).
      let id = state.tabs.open_query(db_id, &tab.sql);
      cx.notify();
      id
    });

    let app_for_view = app.clone();
    let entity = cx.new(|cx| QueryView::new(app_for_view, tab_id.clone(), window, cx));
    self.views.insert(tab_id.clone(), TabView::Query(entity));
    tab_id
  }

  // ------------------------------------------------------------ source switching

  /// Switch the current source: the sidebar shows its tree, the content area switches to its most recent tab.
  ///
  /// The single entry point for multi-file scenarios (the list at the top of the sidebar). Both tree
  /// and content follow along, avoiding a "tree is A, table is B" mismatch.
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

    // The sidebar now shows all sources at once; switching just points the content area at that db's most recent tab.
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

  /// Close a source: close its tabs, evict its connection and table cache, and remove its root from the sidebar.
  ///
  /// No intermediate state of "keep tabs but close source": tabs are bound to `db_id`, and once the
  /// source is gone a query would only yield "no source open", so close them together.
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
      // Table data cache is keyed `db_id::target`; drop the whole prefix.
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
      state.set_status(StatusLine::SourceClosed { name }, cx)
    });
    cx.notify();
  }

  /// Open the "import CSV" dialog (P2-5).
  ///
  /// A successful import yields a new `.duckdb` path, reused directly via `open_payload`:
  /// tree, column metadata and completion data all land at once, no dedicated "refresh" path needed.
  pub fn open_load_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let service = self.app.read(cx).service.clone();
    let this = cx.entity().downgrade();
    let dialog = self.load_csv.clone();

    open_load_csv(
      dialog,
      self.app.clone(),
      service,
      window,
      cx,
      move |path, cx| {
        if let Some(root) = this.upgrade() {
          root.update(cx, |root, cx| root.open_duckdb(path, cx));
        }
      },
    );
  }

  // ------------------------------------------------------------ open source

  /// Open a `.duckdb` file. The path is supplied by the caller (system file dialog comes in P4).
  pub fn open_duckdb(&mut self, path: impl Into<String>, cx: &mut Context<Self>) {
    self.open_payload(DialectPayload::duckdb(path), cx);
  }

  /// Open a folder.
  pub fn open_folder(&mut self, path: impl Into<String>, cx: &mut Context<Self>) {
    self.open_payload(DialectPayload::folder(path), cx);
  }

  /// Open a single file (csv / parquet / xlsx).
  pub fn open_file(&mut self, path: impl Into<String>, cx: &mut Context<Self>) {
    self.open_payload(DialectPayload::file(path), cx);
  }

  /// Open the system "open file" dialog.
  ///
  /// §5.1 warns that `blocking_*` deadlocks on the GPUI main thread, so go through the
  /// `prompt_for_paths` oneshot channel and await the result in the background.
  pub fn pick_source(&mut self, folders: bool, _window: &mut Window, cx: &mut Context<Self>) {
    let locale = self.app.read(cx).locale;
    let receiver = cx.prompt_for_paths(PathPromptOptions {
      files: !folders,
      directories: folders,
      multiple: false,
      prompt: Some(if folders {
        locale.text(Text::SelectFolder).into()
      } else {
        locale.text(Text::SelectFile).into()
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

  /// Implementation of opening a source. `persist = false` is only used for startup restore (see [`Self::restore_session`]).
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

    // A newly opened (or reactivated) source should point the content area at its own tabs;
    // if it has none yet, clear the active item so the content area shows the empty state, not another db's table.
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
        StatusLine::Reading {
          name: payload.path.clone().unwrap_or_default(),
        },
        cx,
      );
    });

    let service = self.app.read(cx).service.clone();
    let tree = self.tree.clone();
    let payload_for_meta = payload.clone();
    // The load task needs the id once more; the method also returns it to the caller (restore
    // needs ids in order to rebuild tabs), so keep a clone here.
    let db_id_for_load = db_id.clone();

    cx.spawn(async move |this, cx| {
      let payload_for_tree = payload_for_meta.clone();
      // Fetch the tree and column metadata together: `get_db` only returns table names, while
      // completion needs column names and types. Both calls run serially in one background task
      // to avoid an intermediate state of "tree present, completion still empty".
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

          // All sources go into one tree: the sidebar no longer needs to "show only the current db".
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
              state.set_status(StatusLine::SourceOpened { tables: count }, cx);
            }
          });
        }
        Err(err) => {
          log::warn!(
            "打开数据源失败({}): {err}",
            payload_for_meta.path.as_deref().unwrap_or("-")
          );
          root.app.update(cx, |state, cx| {
            let locale = state.locale;
            state.set_status(StatusLine::failed(Text::OpenFailed, &err, locale), cx);
            state.push_notice(
              NoticeLevel::Error,
              NoticeBody::failed(Text::OpenSourceFailed, &err, locale),
            );
            cx.notify();
          });
        }
      });
    })
    .detach();

    db_id
  }

  // ---------------------------------------------------------------- tabs

  fn open_node(&mut self, db_id: &str, node: &DbNode, window: &mut Window, cx: &mut Context<Self>) {
    if !node.kind.is_openable() {
      return;
    }

    // When opening a table from another source, switch to it first: later queries, completion and
    // the status bar follow `db_list.active`, otherwise "table is B's, current source still A" happens.
    self.activate_source(db_id, cx);

    // The old version opened an information_schema table view for schema nodes;
    // P1 queries tables under the tree by the `schema.` prefix directly, avoiding another command for a view.
    let (target, title, display) = match node.kind {
      NodeKind::Schema => (
        format!("{}.*", node.id),
        TabTitle::Schema(node.name.clone()),
        node.name.clone(),
      ),
      _ => (
        node.id.clone(),
        TabTitle::Name(node.name.clone()),
        node.name.clone(),
      ),
    };

    let app = self.app.clone();
    let tab_id = app.update(cx, |state, cx| {
      let id = state.tabs.open_table(db_id, &target, None, title);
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
    // A new tab is itself a "session change", so persist immediately: still recoverable if the process is killed.
    self.app.update(cx, |state, _| state.persist_session());
    cx.notify();
  }

  /// Create a new query tab (`Ctrl-N` / sidebar button / context menu).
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
          self.app.update(cx, |state, cx| {
            state.set_status(StatusLine::NoSourceSelected, cx)
          });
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

  /// History row gesture (design 0008): put a statement into the workspace.
  ///
  /// The sidebar only has a string, and the root is the one place that knows which tab is
  /// active, so the routing lives here:
  ///
  /// - active tab is a query -> load it there (the editor's `set_value` keeps the caret and
  ///   the undo stack when the text is already the same);
  /// - active tab is a table, or nothing is open -> open a query tab, because there is no
  ///   editor to fill.
  ///
  /// It only loads. Running stays a deliberate act (the toolbar button or Ctrl-Enter): a double
  /// click in a browsing list should never execute SQL against a user's database.
  fn fill_query(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
    let active = self.app.read(cx).tabs.active_id.clone();
    let query_view = active.as_ref().and_then(|id| match self.views.get(id) {
      Some(TabView::Query(view)) => Some(view.clone()),
      _ => None,
    });

    if let Some(view) = query_view {
      view.update(cx, |view, cx| view.set_sql(sql, window, cx));
    } else {
      let db_id = self
        .app
        .read(cx)
        .db_list
        .active_id
        .clone()
        .unwrap_or_default();
      self.open_query_tab(&db_id, sql, window, cx);
    }
    cx.notify();
  }

  /// Write `history.sql` and report where it went in the status bar (the same line the CSV
  /// export uses).
  fn export_history(&mut self, cx: &mut Context<Self>) {
    let started = std::time::Instant::now();
    let result = self.app.read(cx).export_history();
    match result {
      Ok(path) => {
        let status = StatusLine::Exported {
          path: path.display().to_string(),
          millis: started.elapsed().as_millis(),
        };
        self
          .app
          .update(cx, |state, cx| state.set_status(status, cx));
      }
      Err(err) => {
        log::warn!("导出执行历史失败: {err}");
        self.app.update(cx, |state, cx| {
          state.push_notice(NoticeLevel::Error, NoticeBody::Sentence(Text::ExportFailed));
          cx.notify();
        });
      }
    }
    cx.notify();
  }

  /// Close a tab. When the current tab closes, activate the next one with "left neighbor first".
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
      // Tabs bind to a source: clicking a tab moves the current source along, so the sidebar's copper
      // marker knows which row to mark (in v2 all sources are visible at once, there's no "swap tree" action).
      if let Some(db_id) = &db_id {
        state.db_list.activate(db_id);
      }
      state.persist_session();
      cx.notify();
    });

    // On restore only the active tab is queried; the rest are caught up here (see `restore_session`).
    if self.pending_refresh.remove(tab_id)
      && let Some(TabView::Table(view)) = self.views.get(tab_id).cloned()
    {
      log::debug!("恢复的标签首次取数: {tab_id}");
      view.update(cx, |view, cx| view.refresh(cx));
    }
    cx.notify();
  }

  /// Store the width the shell split was released at.
  ///
  /// The state layer clamps and writes the settings file; the view only forwards the measured
  /// panel width, which is what actually has to survive a restart.
  fn commit_sidebar_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
    self.app.update(cx, |state, cx| {
      state.set_sidebar_width(f32::from(width), cx)
    });
  }

  /// Reorder tabs (drag, or the "move left / right" context menu).
  pub fn move_tab(&mut self, tab_id: &str, to: usize, cx: &mut Context<Self>) {
    let changed = self.app.update(cx, |state, cx| {
      let changed = state.tabs.move_tab(tab_id, to);
      if changed {
        // Tab order is part of the session: without saving it, order reverts to open order after restart.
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

  /// For other modules (and tests) to inspect open tabs.
  pub fn tab_count(&self) -> usize {
    self.views.len()
  }
}

impl Render for AppRoot {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let active = self.active_view(cx);
    let has_active = active.is_some();
    let status = self.app.read(cx).status.clone();
    let locale = self.app.read(cx).locale;
    let tabs = self.app.read(cx).tabs.tabs.clone();
    let active_id = self.app.read(cx).tabs.active_id.clone();
    let db_name = self
      .app
      .read(cx)
      .db_list
      .active()
      .map(|entry| entry.display_name.clone())
      .unwrap_or_else(|| locale.text(Text::NoSource).to_string());
    let has_source = self.app.read(cx).db_list.active().is_some();
    // The split remembers the width the user dragged it to, fitted to this window: `settings.json`
    // can say 520 px from a much wider screen.
    let sidebar_width = px(fit_sidebar_width(
      self.app.read(cx).settings.sidebar_width,
      f32::from(window.viewport_size().width),
    ));
    let unread = self.app.read(cx).unread_notices();
    let notices = self.app.read(cx).notices.clone();
    let toasts: Vec<Notice> = self
      .toasts
      .iter()
      .filter_map(|id| notices.iter().find(|notice| notice.id == *id).cloned())
      .collect();
    let mut toast_views: Vec<gpui_kit::Div> = Vec::new();
    for notice in &toasts {
      toast_views.push(self.render_toast(notice, cx));
    }
    // Vertically centred card for the clear confirmation; the render method needs a top edge
    // because the card is positioned absolutely (a flex wrapper would swallow backdrop clicks).
    let confirm_top = (window.viewport_size().height - px(150.)) * 0.5;

    gpui_kit::component::v_flex()
      .id("app-root")
      .relative()
      .size_full()
      .min_h_0()
      // Focusable so the transient surfaces can take focus and receive Escape.
      .track_focus(&self.focus)
      // Global actions: Ctrl-N new query, Ctrl-W close current tab.
      //
      // `.id()` is required: `on_action` belongs to `InteractiveElement`, which only
      // `Stateful` elements provide. A `Div` without an id only implements style and layout.
      //
      // Bound on the root view rather than `cx.bind_keys`'s global scope: `Ctrl-W` has a
      // "delete previous word" default binding in many inputs (Kit's Input uses
      // `alt-backspace`/`ctrl-backspace`, no conflict here), but scoping tab actions to
      // the app root is safer-future editor integration won't clash with the editor's own keys.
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
      .child(self.render_title_bar(window, cx))
      .child(
        // Shell split: source tree | work area, with Kit's resize handle on the seam.
        //
        // The tree used to be a fixed 272 px column with a `border_r_1`, so the line was
        // decoration and could not be dragged. It is a `h_resizable` group now: the handle
        // paints the seam itself (hairline at rest, a pill that grows while engaged, a
        // `col-resize` cursor over a band that straddles the boundary), so the sidebar carries
        // no right border - a border there would double the line.
        div().flex_1().min_h_0().w_full().child(
          gpui_kit::component::h_resizable("shell-split")
            .on_resize({
              let root = cx.entity().downgrade();
              move |state, _window, cx| {
                // Fires when the divider is released (or the drag is cancelled), never per
                // move: one settings write per gesture.
                let Some(width) = state.read(cx).sizes().first().copied() else {
                  return;
                };
                if let Some(root) = root.upgrade() {
                  root.update(cx, |root, cx| root.commit_sidebar_width(width, cx));
                }
              }
            })
            // Sidebar: one tree holds all sources (search, list header and empty state all live in the tree view).
            .child(
              gpui_kit::component::resizable_panel()
                .size(sidebar_width)
                .size_range(px(SIDEBAR_MIN_WIDTH)..px(SIDEBAR_MAX_WIDTH))
                // `fixed`: a wider window gives the extra room to the work area instead of
                // widening the tree in proportion.
                .fixed()
                .child(div().size_full().min_h_0().child(self.tree.clone())),
            )
            // Content: tab bar + current view.
            .child(
              gpui_kit::component::resizable_panel().child(
                gpui_kit::component::v_flex()
                  .size_full()
                  .min_w_0()
                  .min_h_0()
                  .child(self.render_tab_bar(&tabs, active_id.as_deref(), muted, cx))
                  .child(
                    div()
                      .flex_1()
                      .min_h_0()
                      .w_full()
                      .when_some(active, |this, view| this.child(view.into_any()))
                      // No active tab shows the empty state: with multiple sources, "tabs exist but none selected"
                      // is normal (just switched to a db that has no tabs yet).
                      .when(!has_active, |this| {
                        this.child(self.render_empty_state(muted, has_source, cx))
                      }),
                  ),
              ),
            ),
        ),
      )
      .child(
        StatusBar::new()
          .left(div().text_xs().child(SharedString::from(db_name)))
          .left(div().text_xs().child(" · "))
          .left(
            div()
              .text_xs()
              .child(SharedString::from(status.text(locale))),
          )
          .right(
            // Notification centre: a dot marks unread entries; the panel lists history.
            div()
              .relative()
              .child(
                Button::new("notifications")
                  .ghost()
                  .xsmall()
                  .icon(Icon::new(IconName::Bell))
                  .tooltip(locale.notifications_tooltip(unread))
                  .on_click(cx.listener(|this, _, _, cx| {
                    this.notice_panel_open = !this.notice_panel_open;
                    if this.notice_panel_open {
                      this.app.update(cx, |state, cx| {
                        state.mark_notices_read();
                        cx.notify();
                      });
                    }
                    cx.notify();
                  })),
              )
              .when(unread > 0, |this| {
                this.child(
                  div()
                    .absolute()
                    .top(px(3.))
                    .right(px(3.))
                    .w(px(5.))
                    .h(px(5.))
                    .rounded_full()
                    .bg(cx.theme().sidebar_primary),
                )
              }),
          ),
      )
      // Toasts: bottom centre, above the status bar; each auto-dismisses after 5 s.
      .when(!toast_views.is_empty(), |this| {
        this.child(
          gpui_kit::component::v_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(30.))
            .items_center()
            .gap_2()
            .children(toast_views),
        )
      })
      .when(self.notice_panel_open, |this| {
        this.child(self.render_notice_panel(cx))
      })
      // "SQL copied" pill: bottom centre, 1.5 s, gone without leaving a trace.
      .when(self.copied_sql, |this| {
        this.child(
          div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(34.))
            .flex()
            .justify_center()
            .child(
              gpui_kit::component::h_flex()
                .items_center()
                .gap_2()
                .h(px(28.))
                .px_3()
                .rounded_full()
                .bg(cx.theme().popover)
                .border_1()
                .border_color(cx.theme().border)
                .shadow_lg()
                .child(
                  Icon::new(IconName::Check)
                    .xsmall()
                    .text_color(cx.theme().sidebar_primary),
                )
                .child(
                  div()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(locale.text(Text::CopiedSql)),
                ),
            ),
        )
      })
      // Update surface: a click-catching layer closes it, then the panel sits above it.
      .when(self.update.read(cx).open(), |this| {
        this
          .child(self.render_update_overlay(cx))
          .child(self.update.clone())
      })
      // History surfaces (design 0008): the preview card and the clear confirmation. Each
      // carries its own click-catching layer, so the order is backdrop -> card.
      .when(self.history_preview.is_some(), |this| {
        // Level with the row it describes, but never above the toolbar and never so low that
        // the card runs off the window.
        let viewport = window.viewport_size();
        let top = self
          .history_preview_top
          .max(px(112.))
          .min((viewport.height - px(560.)).max(px(112.)));
        this.child(self.render_history_preview(sidebar_width, top, cx))
      })
      .when(self.confirm_clear_history, |this| {
        this.child(self.render_clear_history_confirm(confirm_top, cx))
      })
      // Esc closes whichever surface is on top. The handler is only attached while one is
      // open, so an unopened preview does not swallow the key from the search box.
      .when(
        self.history_preview.is_some() || self.confirm_clear_history,
        |this| {
          this.on_action(cx.listener(|this, _: &crate::DismissOverlay, _, cx| {
            this.close_history_preview(cx);
            this.confirm_clear_history = false;
            cx.notify();
          }))
        },
      )
  }
}

impl AppRoot {
  /// Custom title bar (design v4, `docs/design/0003_titlebar_menu.html`).
  ///
  /// Kit's `TitleBar` hard-codes its caption cells to `TITLE_BAR_HEIGHT` (34) and appends them
  /// itself, so the 44×36 flush-right cluster cannot be expressed with it. The bar is drawn
  /// here instead; `TitleBar::window_options()` still owns the transparent caption, and on
  /// Windows the OS turns every `WindowControlArea` into a caption hit test - dragging,
  /// double-click maximize and the three control cells need no click handlers.
  fn render_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let maximized = window.is_maximized();
    let (paper, line, ink, muted, hover, danger, accent) = {
      let theme = cx.theme();
      (
        theme.sidebar,
        theme.title_bar_border,
        theme.sidebar_foreground,
        theme.sidebar_foreground.opacity(0.55),
        theme.list_hover,
        theme.danger,
        theme.sidebar_primary,
      )
    };
    let locale = self.app.read(cx).locale;
    let language_preference = self.app.read(cx).settings.language;
    let theme_preference = self.app.read(cx).settings.theme;
    let theme_tooltip = locale.theme_tooltip(theme_preference, theme::is_dark(cx));

    // The trigger shows "there is a result worth looking at", not "check is running":
    // the badge never changes the button geometry (design 0007).
    let update_phase = self.update.read(cx).phase().clone();
    let checking = matches!(update_phase, UpdatePhase::Checking);
    let has_update = matches!(update_phase, UpdatePhase::Available(_));
    let update_icon = if checking {
      IconName::Loader
    } else {
      // RefreshCw: "take another look". It is deliberately the glyph the table toolbar uses for
      // re-running a query - same verb, and the two never share a row (title bar vs result bar).
      IconName::RefreshCw
    };
    let update_tooltip = match &update_phase {
      UpdatePhase::Available(info) => locale.update_available(
        &format!("v{}", running_version()),
        &format!("v{}", info.version),
      ),
      _ => locale.text(Text::Update).to_string(),
    };

    // Menu callbacks update the root later; keep handles instead of borrowing `self`.
    let file_root = cx.entity();
    let folder_root = cx.entity();

    div()
      .id("title-bar")
      .flex()
      .flex_row()
      .items_center()
      .h(px(36.))
      .w_full()
      .bg(paper)
      .border_b_1()
      .border_color(line)
      .pl(px(12.))
      // Only the empty regions own the drag area. A `Drag` ancestor would win the caption hit
      // test for every child (GPUI returns the first registered window-control hitbox), making
      // the actions and the three control cells unclickable - the bug this structure avoids.
      .child(
        div()
          .id("title-brand")
          .window_control_area(WindowControlArea::Drag)
          .text_size(px(13.))
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(ink)
          .child("Folio"),
      )
      .child(div().w(px(1.)).h(px(16.)).mx(px(12.)).bg(line))
      .child(
        gpui_kit::component::h_flex()
          .items_center()
          .gap_1()
          .child(
            Button::new("title-open")
              .ghost()
              .small()
              .h(px(28.))
              .label(locale.text(Text::Open))
              .dropdown_caret(true)
              .dropdown_menu(move |menu, _, _| {
                let file_root = file_root.clone();
                let folder_root = folder_root.clone();
                menu
                  .item(PopupMenuItem::new(locale.text(Text::OpenFile)).on_click(
                    move |_, window, cx| {
                      file_root.update(cx, |root, cx| root.pick_source(false, window, cx));
                    },
                  ))
                  .item(PopupMenuItem::new(locale.text(Text::OpenFolder)).on_click(
                    move |_, window, cx| {
                      folder_root.update(cx, |root, cx| root.pick_source(true, window, cx));
                    },
                  ))
              }),
          )
          .child(
            Button::new("title-new")
              .ghost()
              .small()
              .h(px(28.))
              .label(locale.text(Text::New))
              .tooltip(locale.text(Text::NewQueryShortcut))
              .on_click(cx.listener(|this, _, window, cx| this.open_query_tab("", "", window, cx))),
          )
          .child(
            Button::new("title-import")
              .ghost()
              .small()
              .h(px(28.))
              .label(locale.text(Text::Import))
              .tooltip(locale.text(Text::ImportCsv))
              .on_click(cx.listener(|this, _, window, cx| this.open_load_csv(window, cx))),
          ),
      )
      .child(
        div()
          .id("title-drag")
          .flex_1()
          .min_w(px(24.))
          .h_full()
          .window_control_area(WindowControlArea::Drag)
          .when(!cfg!(target_os = "windows"), |this| {
            this
              .on_double_click(|_, window, _| window.zoom_window())
              .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
              })
          }),
      )
      .child(
        // Update: the lowest-frequency, externally dependent action sits furthest from the
        // window controls; theme (most frequent) stays next to the separator (design 0007).
        div()
          .relative()
          .child(
            Button::new("title-update")
              .ghost()
              .with_size(gpui_kit::component::Size::Medium)
              .w(px(28.))
              .h(px(28.))
              .icon(Icon::new(update_icon))
              .tooltip(update_tooltip)
              .on_click(cx.listener(|this, _, _, cx| {
                let open = !this.update.read(cx).open();
                let panel = this.update.clone();
                panel.update(cx, |panel, cx| panel.set_open(open, cx));
                cx.notify();
              })),
          )
          .when(has_update, |this| {
            this.child(
              div()
                .id("update-dot")
                .absolute()
                .top(px(3.))
                .right(px(3.))
                .w(px(5.))
                .h(px(5.))
                .rounded_full()
                .bg(accent)
                .test_support(),
            )
          }),
      )
      // 2 px between the three icon buttons: same size, different semantics.
      .child(div().w(px(2.)))
      .child(
        // Language entry: a menu, not a cycle. With three states, two of them are
        // indistinguishable from a bare icon, and the language names stay endonyms so they are
        // findable from any interface language (design 0006).
        Button::new("title-language")
          .ghost()
          .with_size(gpui_kit::component::Size::Medium)
          .w(px(28.))
          .h(px(28.))
          .icon(Icon::new(IconName::Languages))
          .tooltip(locale.language_tooltip(language_preference))
          .dropdown_menu({
            let root = cx.entity();
            move |menu, _, cx| {
              let state = root.read(cx).app.read(cx);
              let preference = state.settings.language;
              let resolved = state.locale;
              let app_sys = root.read(cx).app.clone();
              let app_zh = root.read(cx).app.clone();
              let app_en = root.read(cx).app.clone();
              menu
                .item(
                  PopupMenuItem::new(locale.system_choice(resolved))
                    .checked(preference == LanguagePreference::System)
                    .on_click(move |_, _, cx: &mut App| {
                      app_sys.update(cx, |state, cx| {
                        state.set_language(LanguagePreference::System, cx)
                      });
                    }),
                )
                .item(
                  PopupMenuItem::new(Locale::ZhHans.endonym())
                    .checked(preference == LanguagePreference::ZhHans)
                    .on_click(move |_, _, cx: &mut App| {
                      app_zh.update(cx, |state, cx| {
                        state.set_language(LanguagePreference::ZhHans, cx)
                      });
                    }),
                )
                .item(
                  PopupMenuItem::new(Locale::En.endonym())
                    .checked(preference == LanguagePreference::En)
                    .on_click(move |_, _, cx: &mut App| {
                      app_en.update(cx, |state, cx| {
                        state.set_language(LanguagePreference::En, cx)
                      });
                    }),
                )
            }
          }),
      )
      // 2 px between the two icon buttons: same size, different semantics.
      .child(div().w(px(2.)))
      .child(
        // A menu, like the language entry next to it: the glyph says "appearance" and the check
        // mark says which mode is on, so the icon no longer has to carry the state (three modes,
        // three glyphs, and "follow system" was indistinguishable from the side it resolved to).
        Button::new("title-theme")
          .ghost()
          .with_size(gpui_kit::component::Size::Medium)
          .w(px(28.))
          .h(px(28.))
          .icon(Icon::new(IconName::SunMoon))
          .tooltip(theme_tooltip)
          .dropdown_menu({
            let app = self.app.clone();
            move |menu, _, cx| {
              let dark = theme::is_dark(cx);
              let preference = app.read(cx).settings.theme;
              let app_system = app.clone();
              let app_light = app.clone();
              let app_dark = app.clone();
              menu
                .item(
                  PopupMenuItem::new(locale.system_theme_choice(dark))
                    .checked(preference == ThemePreference::System)
                    .on_click(move |_, window, cx: &mut App| {
                      app_system
                        .update(cx, |state, cx| state.set_theme(ThemePreference::System, cx));
                      theme::apply(ThemePreference::System, Some(window), cx);
                    }),
                )
                .item(
                  PopupMenuItem::new(locale.text(Text::Light))
                    .checked(preference == ThemePreference::Light)
                    .on_click(move |_, window, cx: &mut App| {
                      app_light.update(cx, |state, cx| state.set_theme(ThemePreference::Light, cx));
                      theme::apply(ThemePreference::Light, Some(window), cx);
                    }),
                )
                .item(
                  PopupMenuItem::new(locale.text(Text::Dark))
                    .checked(preference == ThemePreference::Dark)
                    .on_click(move |_, window, cx: &mut App| {
                      app_dark.update(cx, |state, cx| state.set_theme(ThemePreference::Dark, cx));
                      theme::apply(ThemePreference::Dark, Some(window), cx);
                    }),
                )
            }
          }),
      )
      .child(div().w(px(1.)).h(px(16.)).ml(px(10.)).bg(line))
      .child(Self::caption_cell(
        "window-min",
        IconName::WindowMinimize,
        WindowControlArea::Min,
        muted,
        ink,
        hover,
        None,
      ))
      .child(Self::caption_cell(
        "window-max",
        if maximized {
          IconName::WindowRestore
        } else {
          IconName::WindowMaximize
        },
        WindowControlArea::Max,
        muted,
        ink,
        hover,
        None,
      ))
      .child(Self::caption_cell(
        "window-close",
        IconName::WindowClose,
        WindowControlArea::Close,
        muted,
        ink,
        hover,
        Some(danger),
      ))
  }

  /// One window control cell: 44×36, flush right, square hover.
  ///
  /// Windows resolves the click through the caption hit test; other platforms fall back to the
  /// explicit `on_click`, so the cell still minimizes / zooms / closes.
  fn caption_cell(
    id: &'static str,
    icon: IconName,
    area: WindowControlArea,
    muted: gpui_kit::Hsla,
    ink: gpui_kit::Hsla,
    hover: gpui_kit::Hsla,
    close_bg: Option<gpui_kit::Hsla>,
  ) -> impl IntoElement {
    div()
      .id(id)
      .flex()
      .items_center()
      .justify_center()
      .w(px(44.))
      .h_full()
      .text_size(px(12.))
      .text_color(muted)
      .window_control_area(area)
      .hover(move |this| match close_bg {
        Some(danger) => this.bg(danger).text_color(white()),
        None => this.bg(hover).text_color(ink),
      })
      .when(!cfg!(target_os = "windows"), move |this| {
        this.on_click(move |_, window, _| match area {
          WindowControlArea::Min => window.minimize_window(),
          WindowControlArea::Max => window.zoom_window(),
          WindowControlArea::Close => window.remove_window(),
          WindowControlArea::Drag => {}
        })
      })
      .child(Icon::new(icon))
  }
}

impl AppRoot {
  /// Icon and colour for a notice level.
  fn notice_visual(
    &self,
    level: NoticeLevel,
    cx: &mut Context<Self>,
  ) -> (IconName, gpui_kit::Hsla) {
    let theme = cx.theme();
    match level {
      NoticeLevel::Info => (IconName::Info, theme.info),
      NoticeLevel::Success => (IconName::CircleCheck, theme.success),
      NoticeLevel::Warning => (IconName::TriangleAlert, theme.warning),
      NoticeLevel::Error => (IconName::CircleAlert, theme.danger),
    }
  }

  /// One toast at the bottom centre; auto-dismiss is scheduled by the state observer.
  ///
  /// 480 wide (design said 380): the messages here are whole Chinese sentences - "已导入 N 行" or
  /// a DuckDB error - and at 380 they wrapped to three lines whenever a column name appeared.
  /// `max_w_full` keeps a toast inside a window narrowed below that.
  ///
  /// Icon and close sit on the first line (`items_start`, like the notification rows): a DuckDB
  /// file-conflict message runs six lines, and centring them left the icon floating mid-card.
  fn render_toast(&self, notice: &Notice, cx: &mut Context<Self>) -> gpui_kit::Div {
    let (icon, color) = self.notice_visual(notice.level, cx);
    let id = notice.id;
    let locale = self.app.read(cx).locale;

    gpui_kit::component::h_flex()
      .w(px(480.))
      .max_w_full()
      .px_3()
      .py_2()
      .gap_2()
      .items_start()
      .rounded(cx.theme().radius_lg)
      .border_1()
      .border_color(cx.theme().border)
      .bg(cx.theme().popover)
      .shadow_lg()
      .child(Icon::new(icon).small().text_color(color).mt(px(2.)))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .text_sm()
          .child(SharedString::from(notice.body.text(locale))),
      )
      .child(
        Button::new(SharedString::from(format!("toast-close-{id}")))
          .ghost()
          .xsmall()
          .icon(Icon::new(IconName::X))
          .on_click(cx.listener(move |this, _, _, cx| {
            this.toasts.retain(|toast| *toast != id);
            cx.notify();
          })),
      )
  }

  /// Open the preview card for one run, and mark its row in the sidebar.
  ///
  /// The mark travels down to the tree view instead of being derived there: the card lives on
  /// the root, and the tick has to land on the row the card belongs to - the same brass tick a
  /// run that is currently in the editor gets.
  fn open_history_preview(
    &mut self,
    entry: app_service::HistoryEntry,
    top: Pixels,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    self
      .tree
      .update(cx, |tree, cx| tree.set_previewed(Some(entry.at_ms), cx));
    self.history_preview = Some(entry);
    self.history_preview_top = top;
    // Take focus so Escape reaches `DismissOverlay`; a click on a row focuses nothing.
    window.focus(&self.focus, cx);
    cx.notify();
  }

  /// Close the card and take its mark off the row.
  fn close_history_preview(&mut self, cx: &mut Context<Self>) {
    if self.history_preview.take().is_some() {
      self
        .tree
        .update(cx, |tree, cx| tree.set_previewed(None, cx));
      cx.notify();
    }
  }

  /// Full statement card (design 0008): what a single click on a history row opens.
  ///
  /// A floating card rather than a wider sidebar: the row can only show one truncated line, and
  /// a 272 px column cannot widen itself for a forty-line statement. It is anchored to the
  /// sidebar's right edge, below the query toolbar, so it never covers the list it came from.
  fn render_history_preview(
    &self,
    sidebar_width: Pixels,
    top: Pixels,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let Some(entry) = self.history_preview.clone() else {
      return div().into_any_element();
    };
    let theme = cx.theme();
    let locale = self.app.read(cx).locale;
    let (bg, border, fg, muted, radius) = (
      theme.popover,
      theme.border,
      theme.foreground,
      theme.muted_foreground,
      theme.radius_lg,
    );
    let mono = theme.mono_font_family.clone();
    let danger = theme.danger;
    let stamp = format!(
      "{} {}",
      crate::format::history_day_label(entry.at_ms, now_millis(), locale),
      crate::format::history_clock(entry.at_ms)
    );
    let meta_rows = if entry.ok {
      locale.history_rows(entry.rows)
    } else {
      locale.text(Text::Failed).to_string()
    };
    let source = entry
      .source
      .as_deref()
      .and_then(|path| {
        std::path::Path::new(path)
          .file_name()
          .map(|name| name.to_string_lossy().to_string())
      })
      .unwrap_or_default();
    let sql_for_copy = entry.sql.clone();

    div()
      // The wrapper is itself absolute and full-size: `left`/`top` on the card resolve against
      // this element, not against the zero-height flex slot it occupies at the end of the root.
      //
      // Clicking the wrapper closes the preview; the card stops that mousedown so clicks on
      // its buttons are not swallowed first. A sibling backdrop does **not** work here: mouse
      // dispatch walks by z-index, and the full-size layer took the click before the card.
      .absolute()
      .inset_0()
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(|this, _, _, cx| {
          this.close_history_preview(cx);
        }),
      )
      .child(
        gpui_kit::component::v_flex()
          .id("history-preview")
          .absolute()
          // Hard against the sidebar's divider: the card is the continuation of the row it
          // belongs to, so the gap to the list is as small as the shadow allows.
          .left(sidebar_width + px(2.))
          // Level with the top edge of the row that was clicked (its hover band starts there),
          // so the card reads as that row's detail rather than as a floating panel.
          .top(top)
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .w(px(440.))
          .max_h(px(520.))
          .overflow_hidden()
          .rounded(radius)
          .border_1()
          .border_color(border)
          .bg(bg)
          .shadow_lg()
          .child(
            gpui_kit::component::h_flex()
              .items_center()
              .justify_between()
              .h(px(34.))
              .px_3()
              .border_b_1()
              .border_color(border)
              .child(
                div()
                  .text_sm()
                  .font_weight(FontWeight::SEMIBOLD)
                  .child(locale.text(Text::PreviewSql)),
              )
              .child(
                gpui_kit::component::h_flex()
                  .items_center()
                  .gap_1()
                  .child(
                    Button::new("history-preview-copy")
                      .ghost()
                      .xsmall()
                      .icon(Icon::new(IconName::Copy))
                      .label(locale.text(Text::CopySql))
                      .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                          sql_for_copy.clone(),
                        ));
                        // A 1.5 s pill at the bottom: copy is a moment, not a record.
                        this.copied_sql = true;
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                          cx.background_executor()
                            .timer(std::time::Duration::from_millis(1500))
                            .await;
                          let _ = this.update(cx, |this, cx| {
                            this.copied_sql = false;
                            cx.notify();
                          });
                        })
                        .detach();
                      })),
                  )
                  .child(
                    Button::new("history-preview-close")
                      .ghost()
                      .xsmall()
                      .icon(Icon::new(IconName::X))
                      .on_click(cx.listener(|this, _, _, cx| {
                        this.close_history_preview(cx);
                      })),
                  ),
              ),
          )
          .child(
            gpui_kit::component::v_flex()
              .id("history-preview-body")
              .max_h(px(360.))
              .overflow_y_scroll()
              .px_3()
              .py_3()
              .child(
                div()
                  .w_full()
                  .whitespace_normal()
                  .text_size(px(11.5))
                  .line_height(px(18.))
                  .font_family(mono.clone())
                  .text_color(fg)
                  .child(SharedString::from(entry.sql.clone())),
              ),
          )
          .child(
            gpui_kit::component::h_flex()
              .flex_none()
              .items_center()
              .gap_2()
              .h(px(30.))
              .px_3()
              .border_t_1()
              .border_color(border)
              .text_size(px(10.5))
              .font_family(mono.clone())
              .text_color(muted)
              .child(div().child(SharedString::from(stamp)))
              .child(div().w(px(2.)).h(px(2.)).rounded(px(1.)).bg(muted))
              .child(
                div().child(SharedString::from(crate::format::format_elapsed(
                  std::time::Duration::from_millis(entry.elapsed_ms),
                ))),
              )
              .child(div().w(px(2.)).h(px(2.)).rounded(px(1.)).bg(muted))
              .child(
                div()
                  .text_color(if entry.ok { muted } else { danger })
                  .child(SharedString::from(meta_rows)),
              )
              .child(div().flex_1())
              .child(div().min_w_0().truncate().child(SharedString::from(source))),
          ),
      )
      .into_any_element()
  }

  /// "Clear every recorded run?" confirmation. Clearing is final (there is no undo file), so it
  /// never happens straight from the menu.
  fn render_clear_history_confirm(&self, top: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let locale = self.app.read(cx).locale;
    let count = self.app.read(cx).history.len();
    let (bg, border, fg, muted, radius) = (
      theme.popover,
      theme.border,
      theme.foreground,
      theme.muted_foreground,
      theme.radius_lg,
    );

    div()
      .absolute()
      .inset_0()
      // The dim layer *is* the wrapper: a click anywhere outside the card cancels, and the card
      // stops its own mousedown so the buttons still get their click.
      .bg(theme.overlay)
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(|this, _, _, cx| {
          this.confirm_clear_history = false;
          cx.notify();
        }),
      )
      .child(
        // A strip only as tall as the card, so it does not stretch the card to full height.
        div()
          .absolute()
          .left_0()
          .right_0()
          .top(top)
          .flex()
          .justify_center()
          .child(
            gpui_kit::component::v_flex()
              .id("clear-history-card")
              .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
              .w(px(380.))
              .gap_2()
              .p_4()
              .rounded(radius)
              .border_1()
              .border_color(border)
              .bg(bg)
              .shadow_lg()
              .child(
                div()
                  .text_sm()
                  .font_weight(FontWeight::SEMIBOLD)
                  .text_color(fg)
                  .child(locale.text(Text::ClearHistoryTitle)),
              )
              .child(
                div()
                  .text_xs()
                  .text_color(muted)
                  .child(locale.history_clear_body(count)),
              )
              .child(
                gpui_kit::component::h_flex()
                  .justify_end()
                  .gap_2()
                  .pt_2()
                  .child(
                    Button::new("clear-history-cancel")
                      .ghost()
                      .xsmall()
                      .label(locale.text(Text::Cancel))
                      .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_clear_history = false;
                        cx.notify();
                      })),
                  )
                  .child(
                    Button::new("clear-history-confirm")
                      .danger()
                      .xsmall()
                      .label(locale.text(Text::ClearHistory))
                      .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_clear_history = false;
                        this.history_preview = None;
                        this.app.update(cx, |state, cx| {
                          state.clear_history(cx);
                          state.push_notice(
                            NoticeLevel::Info,
                            NoticeBody::Sentence(Text::HistoryCleared),
                          );
                        });
                        cx.notify();
                      })),
                  ),
              ),
          ),
      )
  }

  /// Notification centre panel, anchored above the bell.
  /// Transparent layer under the update panel: a click anywhere outside closes it.
  fn render_update_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
    div()
      .id("update-overlay")
      .absolute()
      .inset_0()
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(|this, _, _, cx| {
          let panel = this.update.clone();
          panel.update(cx, |panel, cx| panel.set_open(false, cx));
          cx.notify();
        }),
      )
  }

  fn render_notice_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let theme = cx.theme();
    let locale = self.app.read(cx).locale;
    let (bg, border, muted, fg, radius) = (
      theme.popover,
      theme.border,
      theme.muted_foreground,
      theme.foreground,
      theme.radius_lg,
    );
    let notices = self.app.read(cx).notices.clone();
    let empty = notices.is_empty();

    let mut rows = Vec::new();
    for notice in notices.iter().take(20) {
      let (icon, color) = self.notice_visual(notice.level, cx);
      rows.push(
        gpui_kit::component::h_flex()
          .items_start()
          .gap_2()
          .px_3()
          .py_2()
          .border_b_1()
          .border_color(border)
          .child(Icon::new(icon).xsmall().text_color(color).mt(px(2.)))
          .child(
            gpui_kit::component::v_flex()
              .flex_1()
              .min_w_0()
              .gap_1()
              .child(
                div()
                  .text_sm()
                  .text_color(fg)
                  .child(SharedString::from(notice.body.text(locale))),
              )
              .child(
                div()
                  .text_xs()
                  .text_color(muted)
                  .child(locale.relative_time(notice.at.elapsed().as_secs())),
              ),
          ),
      );
    }

    gpui_kit::component::v_flex()
      .id("notice-panel")
      .absolute()
      .right(px(8.))
      .bottom(px(30.))
      .w(px(340.))
      .max_h(px(380.))
      .overflow_hidden()
      .rounded(radius)
      .border_1()
      .border_color(border)
      .bg(bg)
      .shadow_lg()
      .child(
        gpui_kit::component::h_flex()
          .items_center()
          .justify_between()
          .h(px(34.))
          .px_3()
          .border_b_1()
          .border_color(border)
          .child(
            div()
              .text_sm()
              .font_weight(FontWeight::SEMIBOLD)
              .child(locale.text(Text::Notifications)),
          )
          .child(
            gpui_kit::component::h_flex()
              .items_center()
              .gap_1()
              .when(!empty, |this| {
                this.child(
                  Button::new("notice-clear")
                    .ghost()
                    .xsmall()
                    .label(locale.text(Text::Clear))
                    .on_click(cx.listener(|this, _, _, cx| {
                      this.app.update(cx, |state, cx| {
                        state.clear_notices();
                        cx.notify();
                      });
                      cx.notify();
                    })),
                )
              })
              .child(
                Button::new("notice-close")
                  .ghost()
                  .xsmall()
                  .icon(Icon::new(IconName::X))
                  .on_click(cx.listener(|this, _, _, cx| {
                    this.notice_panel_open = false;
                    cx.notify();
                  })),
              ),
          ),
      )
      .when(empty, |this| {
        this.child(
          div()
            .h(px(72.))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(muted)
            .child(locale.text(Text::NoNotifications)),
        )
      })
      .when(!empty, |this| {
        this.child(
          gpui_kit::component::v_flex()
            .id("notice-list")
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(rows),
        )
      })
  }
}

/// Whether a query tab's editor text differs from the SQL that produced its active result.
///
/// Wall clock in Unix milliseconds, for the history preview's day label.
fn now_millis() -> i64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|elapsed| elapsed.as_millis() as i64)
    .unwrap_or(0)
}

/// One string compare at render time; a stored flag would need every edit path to remember to
/// set and clear it, and `Tab.sql` is already the single source of truth.
fn tab_is_dirty(tab: &crate::state::Tab) -> bool {
  if tab.kind != TabKind::Query {
    return false;
  }
  let Some(result) = tab
    .active_result
    .as_ref()
    .and_then(|id| tab.results.iter().find(|result| &result.id == id))
  else {
    return false;
  };
  result.sql != tab.sql
}

impl AppRoot {
  /// Main tab strip (design 0004): one 36 px paper band, 30 px tabs rising out of it.
  ///
  /// Hand-drawn rather than `TabBar` for three reasons, all of them Kit 0.11 limits:
  /// `Tab` paints **either** an icon or a label (never both, see `tab.rs`), it owns the
  /// selected colours so the brass tick has nowhere to go, and it hides the close button in a
  /// `suffix` that is always visible. Sizes come from `docs/design/0004_tabs_and_sql_panel.html`.
  ///
  /// The strip's hairline is an absolutely-positioned child painted **before** the tabs, so
  /// the active tab's opaque background covers it and the tab merges into the view below.
  /// A `border_b_1` on the container cannot do that: the scroll viewport would clip the
  /// tab's `-1px` overhang.
  fn render_tab_bar(
    &self,
    tabs: &[crate::state::Tab],
    active_id: Option<&str>,
    muted: gpui_kit::Hsla,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let border = cx.theme().border;
    let strip = cx.theme().tab_bar;
    if tabs.is_empty() {
      return div()
        .h(px(36.))
        .border_b_1()
        .border_color(border)
        .into_any_element();
    }

    let marker = theme::marker(cx);
    let title = cx.theme().foreground;
    let quiet = cx.theme().tab_foreground;
    let hover_bg = cx.theme().sidebar_accent;
    let view_bg = cx.theme().background;
    let locale = self.app.read(cx).locale;

    let items = tabs.iter().map(|tab| {
      let active = active_id == Some(tab.id.as_str());
      let hovered = self.hovered_tab.as_deref() == Some(tab.id.as_str());
      let show_close = active || hovered;
      let dirty = tab_is_dirty(tab);

      let is_query = tab.kind == TabKind::Query;
      let id = tab.id.clone();
      let hover_id = tab.id.clone();
      let drag_id = tab.id.clone();
      let drag_label: SharedString = tab.title.render(locale);
      let drop_id = tab.id.clone();

      div()
        .id(SharedString::from(format!("main-tab-{}", tab.id)))
        .relative()
        .flex_shrink_0()
        .h(px(30.))
        .max_w(px(200.))
        .flex()
        .items_center()
        .gap(px(7.))
        .pl(px(14.))
        .pr(px(6.))
        .rounded_t(px(6.))
        .border_1()
        .border_color(if active { border } else { strip })
        .border_b_0()
        .text_size(px(12.5))
        .text_color(if active { title } else { quiet })
        .when(active, |this| {
          this.bg(view_bg).font_weight(FontWeight::MEDIUM)
        })
        // Hover only matters for inactive tabs: an active tab already sits on the canvas.
        .when(!active, |this| {
          this.bg(if hovered { hover_bg } else { strip })
        })
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
          let next = hovered.then(|| hover_id.clone());
          if this.hovered_tab != next {
            this.hovered_tab = next;
            cx.notify();
          }
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.select_tab(&id, cx)))
        .on_drag(
          TabDrag {
            id: drag_id,
            label: drag_label,
          },
          |drag: &TabDrag, _, _, cx| {
            cx.new(|_| TabDragPreview {
              label: drag.label.clone(),
            })
          },
        )
        .drag_over::<TabDrag>(|style, _, _, cx| style.bg(cx.theme().drop_target).rounded_t(px(6.)))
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
        // The brass tick: same detail as the active source in the tree.
        .when(active, |this| {
          this.child(
            div()
              .absolute()
              .left(px(5.))
              .top(px(8.))
              .w(px(2.))
              .h(px(14.))
              .rounded(px(1.))
              .bg(marker),
          )
        })
        .child(
          Icon::new(if is_query {
            IconName::SquareTerminal
          } else {
            IconName::Table
          })
          .size(px(13.))
          .text_color(if active {
            cx.theme().muted_foreground
          } else {
            quiet
          }),
        )
        .child(
          // No `flex_1`: a zero flex-basis would let the strip size the tab from the icon
          // alone and clip every name. Natural width + `min_w_0` shrinks (and ellipsizes) only
          // once the tab hits its 200 px cap.
          div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(tab.title.render(locale)),
        )
        // Fixed 16 px slot: a dirty query shows a brass dot here, and the ✕ takes its place
        // as soon as the pointer arrives, so the row never reflows.
        .child(
          div()
            .flex_shrink_0()
            .w(px(16.))
            .h(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .when(dirty && !show_close, |this| {
              this.child(div().w(px(5.)).h(px(5.)).rounded_full().bg(marker))
            })
            .when(!dirty || show_close, |this| {
              this.child(self.render_tab_close(&tab.id, show_close, cx))
            }),
        )
    });

    div()
      .relative()
      .h(px(36.))
      .flex_shrink_0()
      .w_full()
      .flex()
      .flex_row()
      .items_end()
      .bg(strip)
      // Painted first, so the active tab (a later sibling) covers it where they overlap.
      .child(
        div()
          .absolute()
          .left_0()
          .right_0()
          .bottom_0()
          .h(px(1.))
          .bg(border),
      )
      .child(
        div()
          .id("main-tabs")
          .flex_1()
          .min_w_0()
          .h_full()
          .flex()
          .flex_row()
          .items_end()
          .gap(px(2.))
          .overflow_x_scroll()
          .children(items)
          .child(
            div()
              .id("new-query-tab")
              .flex_shrink_0()
              .w(px(26.))
              .h(px(26.))
              .mb(px(3.))
              .ml(px(6.))
              .flex()
              .items_center()
              .justify_center()
              .rounded(px(5.))
              .text_color(quiet)
              .hover(|this| {
                this
                  .bg(cx.theme().sidebar_accent)
                  .text_color(cx.theme().foreground)
              })
              .child(Icon::new(IconName::Plus).size(px(14.)))
              .on_click(cx.listener(|this, _, window, cx| {
                this.open_query_tab("", "", window, cx);
              })),
          ),
      )
      // Drop target for "drag to the end". `TabBar::last_empty_space` used to be the natural
      // home for this, but it only renders when `suffix`/`menu` exists, so it is a real
      // placeholder outside the strip (tests/tab_drag.rs).
      .child(
        div()
          .id("tab-bar-tail")
          .w(px(120.))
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

  /// The ✕ in a tab: 16×16 hit area, 10 px glyph, invisible until the tab is active or hovered.
  ///
  /// `opacity` rather than `display: none` so the slot keeps its width; being invisible only
  /// while the pointer is elsewhere means it is never clicked by accident.
  fn render_tab_close(
    &self,
    tab_id: &str,
    visible: bool,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let id = tab_id.to_string();
    div()
      .id(SharedString::from(format!("close-{tab_id}")))
      .w(px(16.))
      .h(px(16.))
      .flex()
      .items_center()
      .justify_center()
      .rounded(px(4.))
      .opacity(if visible { 1. } else { 0. })
      .text_color(cx.theme().tab_foreground)
      .hover(|this| {
        this
          .bg(cx.theme().sidebar_accent)
          .text_color(cx.theme().foreground)
      })
      .child(Icon::new(IconName::X).size(px(10.)))
      .on_click(cx.listener(move |this, _, _, cx| {
        // The tab underneath also has an `on_click`; closing must not select it first.
        cx.stop_propagation();
        this.close_tab(&id, cx);
      }))
  }

  fn render_empty_state(
    &self,
    muted: gpui_kit::Hsla,
    has_source: bool,
    cx: &mut Context<Self>,
  ) -> impl IntoElement {
    let locale = self.app.read(cx).locale;
    // With a source restored but no tabs, don't prompt "open a source" again-that makes it look
    // like the previous session failed to restore.
    let (title, hint) = if has_source {
      (Text::EmptyPickTable, Text::EmptyShortcuts)
    } else {
      (Text::EmptyOpenSource, Text::EmptyOpenShortcuts)
    };
    let (title, hint) = (locale.text(title), locale.text(hint));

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

/// The `app-service` index type is the same as the UI's (`BTreeMap<String, ...>`);
/// do a single explicit conversion here so drifting definitions don't pass silently.
fn to_schema_map(index: app_service::SchemaIndex) -> SchemaMap {
  index
}

/// `Arc` is imported only to match `AppState`'s field type; annotated explicitly here to avoid a warning.
const _: Option<Arc<AppState>> = None;
