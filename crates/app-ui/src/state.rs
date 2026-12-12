//! App-level state: collapses the pre-migration zustand stores into a few `Entity`s (§5.3).
//!
//! The old layering was 10 store files plus jotai atom derivations. GPUI has no reducer,
//! so state lives in struct fields, and changes call `cx.notify()`. Split by domain here
//! to avoid one giant struct:
//!
//! | Before | Now |
//! | --- | --- |
//! | `stores/dbList.ts` | [`DbList`] |
//! | `stores/tabs.ts` | [`TabManager`] |
//! | `stores/setting.ts` | `app_service::settings::AppSettings` |
//! | `stores/notifications.ts` | [`AppState::notices`] + 状态栏铃铛（toast 5 秒后收起） |
//!
//! **Deliberately not done**: no fields for `transpose` / `cross` (§5.5 explicitly removes
//! both features, so their state does not enter the new model).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use app_service::DbService;
use app_service::ServiceError;
use app_service::dialect::DialectPayload;
use app_service::history::{HistoryEntry, HistoryService};
use app_service::i18n::{LanguagePreference, Locale, Text};
use app_service::settings::{
  AppSettings, DEFAULT_SIDEBAR_WIDTH, SessionState, SessionTab, SessionTabKind, SettingsService,
  ThemePreference,
};
use gpui_kit::SharedString;
use gpui_kit::prelude::*;

use crate::tree_data::DbTree;

/// An open data source.
#[derive(Debug, Clone)]
pub struct DatabaseEntry {
  pub id: String,
  pub payload: DialectPayload,
  pub display_name: String,
  /// Tree structure; loaded asynchronously after opening.
  pub tree: Option<Arc<DbTree>>,
  /// `schema -> table -> columns`, the source for completion and the schema view.
  /// Corresponds to the old `DBType.meta` (built from `get_db` + `all_columns`).
  pub schema_map: Arc<SchemaMap>,
  /// Default database name, the old `DBType.defaultDatabase`.
  pub default_database: Option<String>,
}

/// Table-structure index used by completion and the structure view.
///
/// Isomorphic to the old `meta`: `Record<schema, Record<table, {name, type}[]>>`.
/// `BTreeMap` keeps completion candidates in a stable order (the same data yields the same
/// list every time, otherwise tests and the user's expectation of candidate order drift).
pub type SchemaMap = BTreeMap<String, BTreeMap<String, Vec<(String, String)>>>;

impl DatabaseEntry {
  /// Converts the structure index into `app-service` completion material.
  pub fn completion_meta(&self) -> app_service::sql_completion::SqlCompletion {
    let mut meta = app_service::sql_completion::SqlCompletion::new((*self.schema_map).clone());
    if let Some(default) = self.default_database.clone() {
      meta = meta.with_default_database(default);
    }
    meta.with_files(self.file_paths())
  }

  /// Full paths offered inside a quoted literal; empty for DuckDB sources.
  ///
  /// A csv / parquet / xlsx source has no table identifiers: its "table name" is a path, so the
  /// quote trigger in the editor suggests these instead. A folder source lists every supported
  /// file it contains, built from the relative keys gathered by `all_columns`.
  fn file_paths(&self) -> Vec<String> {
    match self.payload.dialect.as_str() {
      "file" => self
        .payload
        .path
        .as_deref()
        .map(|path| vec![path.replace('\\', "/")])
        .unwrap_or_default(),
      "folder" => {
        let Some(root) = self.payload.path.as_deref() else {
          return Vec::new();
        };
        let root = root.replace('\\', "/");
        let root = root.trim_end_matches('/');
        self
          .schema_map
          .values()
          .flat_map(|tables| tables.keys())
          .map(|relative| format!("{root}/{}", relative.trim_start_matches("./")))
          .collect()
      }
      _ => Vec::new(),
    }
  }
}

/// Data-source list at the top of the sidebar (corresponds to the old `dbList` store).
pub struct DbList {
  pub items: Vec<DatabaseEntry>,
  pub active_id: Option<String>,
  /// Auto-incrementing counter for data-source ids.
  ///
  /// Ids used to be `items.len() + 1`, which collides once sources can be closed:
  /// open A and B, close A, then open C yields `db-2`, duplicating B, so tabs and
  /// caches point at the wrong database. The counter only increases, so ids stay unique.
  next_id: u64,
}

impl DbList {
  pub fn new() -> Self {
    Self {
      items: Vec::new(),
      active_id: None,
      next_id: 0,
    }
  }

  /// Generates a new data-source id.
  pub fn new_id(&mut self) -> String {
    self.next_id += 1;
    format!("db-{}", self.next_id)
  }

  pub fn active(&self) -> Option<&DatabaseEntry> {
    self
      .active_id
      .as_ref()
      .and_then(|id| self.items.iter().find(|item| &item.id == id))
  }

  pub fn active_payload(&self) -> Option<&DialectPayload> {
    self.active().map(|entry| &entry.payload)
  }

  /// Finds an existing data source by payload (the same path is not opened twice).
  pub fn find_by_payload(&self, payload: &DialectPayload) -> Option<&DatabaseEntry> {
    self.items.iter().find(|item| item.payload == *payload)
  }

  pub fn add(&mut self, entry: DatabaseEntry) -> bool {
    if self.find_by_payload(&entry.payload).is_some() {
      return false;
    }
    self.active_id = Some(entry.id.clone());
    self.items.push(entry);
    true
  }

  pub fn remove(&mut self, id: &str) {
    self.items.retain(|item| item.id != id);
    if self.active_id.as_deref() == Some(id) {
      self.active_id = self.items.first().map(|item| item.id.clone());
    }
  }

  pub fn activate(&mut self, id: &str) -> bool {
    if self.items.iter().any(|item| item.id == id) {
      self.active_id = Some(id.to_string());
      true
    } else {
      false
    }
  }

  pub fn set_tree(&mut self, id: &str, tree: Arc<DbTree>) {
    if let Some(entry) = self.items.iter_mut().find(|item| item.id == id) {
      entry.tree = Some(tree);
    }
  }

  pub fn entry(&self, id: &str) -> Option<&DatabaseEntry> {
    self.items.iter().find(|item| item.id == id)
  }

  pub fn set_schema_map(
    &mut self,
    id: &str,
    schema_map: SchemaMap,
    default_database: Option<String>,
  ) {
    if let Some(entry) = self.items.iter_mut().find(|item| item.id == id) {
      entry.schema_map = Arc::new(schema_map);
      entry.default_database = default_database;
    }
  }
}

impl Default for DbList {
  fn default() -> Self {
    Self::new()
  }
}

/// Tab kind, corresponding to the old `TabContextType` union.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabKind {
  /// Table data view.
  Table,
  /// Schema list (P3 gets a dedicated view; P1 renders it with the same table).
  Schema,
  /// SQL query tab: editor on the left, result sub-tabs below (old editor tab).
  Query,
}

/// How a tab's title is produced (design 0006 §6).
///
/// A table tab is named after the table or file, which is data and never translated. Query
/// and result tabs are numbered, and that number is a *title*, not data - storing the finished
/// sentence would freeze "查询 1" into the session file and into an English UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabTitle {
  /// Table / file name; shown verbatim.
  Name(String),
  /// A schema node: `users (结构)` / `users (structure)`. The name is data, the suffix is not.
  Schema(String),
  /// `查询 2` / `Query 2`.
  Query(usize),
  /// `结果 2` / `Result 2`.
  Result(usize),
}

impl TabTitle {
  pub fn render(&self, locale: Locale) -> SharedString {
    match self {
      Self::Name(name) => SharedString::from(name.clone()),
      Self::Schema(name) => SharedString::from(locale.structure_title(name)),
      Self::Query(index) => SharedString::from(locale.query_tab(*index)),
      Self::Result(seq) => SharedString::from(locale.result_tab(*seq)),
    }
  }

  /// The text to persist.
  ///
  /// Numbered titles are regenerated on restore, so they save as empty; a schema title saves
  /// its bare name and `restore_table_tab` rebuilds the suffix from `target` ending in `.*`.
  pub fn persisted(&self) -> String {
    match self {
      Self::Name(name) | Self::Schema(name) => name.clone(),
      Self::Query(_) | Self::Result(_) => String::new(),
    }
  }
}

/// Plain names are the common case; the other variants are spelled out at the call site.
impl From<&str> for TabTitle {
  fn from(name: &str) -> Self {
    Self::Name(name.to_string())
  }
}

impl From<String> for TabTitle {
  fn from(name: String) -> Self {
    Self::Name(name)
  }
}

#[derive(Debug, Clone)]
pub struct Tab {
  pub id: String,
  pub kind: TabKind,
  pub db_id: String,
  pub title: TabTitle,
  /// Table name / schema name / path, depending on `kind`.
  pub target: String,
  pub schema: Option<String>,
  /// Query tab's editor content. The old version kept it in `docsAtom[id]`; here it lives
  /// with the tab, so closing the tab frees it without a separate cleanup path.
  pub sql: String,
  /// Query tab's result sub-tabs (old `SubTab.children`).
  pub results: Vec<QueryResultTab>,
  /// Id of the currently active sub-tab.
  pub active_result: Option<String>,
}

/// Query result sub-tab. Each SQL execution appends a new one, matching the old
/// "result 1 / result 2 …" naming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryResultTab {
  pub id: String,
  /// 1-based sequence within the query tab; the title is `locale.result_tab(seq)`.
  pub seq: usize,
  pub sql: String,
  /// Whether to apply `limit/offset` to the result (old toolbar's limit toggle).
  pub has_limit: bool,
}

/// Multi-tab manager.
///
/// The old tab state was a `Record<id, TabContextType>` plus an `ids` array in zustand,
/// with jotai's `splitAtom` for derivation. Here it is `Vec<Tab>`: order is the display
/// order, reordering moves array elements, and no second index must be maintained.
#[derive(Default)]
pub struct TabManager {
  pub tabs: Vec<Tab>,
  pub active_id: Option<String>,
  next_id: u64,
}

impl TabManager {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn active(&self) -> Option<&Tab> {
    self
      .active_id
      .as_ref()
      .and_then(|id| self.tabs.iter().find(|tab| &tab.id == id))
  }

  pub fn is_empty(&self) -> bool {
    self.tabs.is_empty()
  }

  fn next_tab_id(&mut self) -> String {
    self.next_id += 1;
    format!("tab-{}", self.next_id)
  }

  /// Opens (or focuses) a table tab. Only one tab per `db_id + target`.
  pub fn open_table(
    &mut self,
    db_id: &str,
    target: &str,
    schema: Option<&str>,
    title: impl Into<TabTitle>,
  ) -> String {
    if let Some(existing) = self
      .tabs
      .iter()
      .find(|tab| tab.kind == TabKind::Table && tab.db_id == db_id && tab.target == target)
    {
      self.active_id = Some(existing.id.clone());
      return existing.id.clone();
    }

    let id = self.next_tab_id();
    self.tabs.push(Tab {
      id: id.clone(),
      kind: TabKind::Table,
      db_id: db_id.to_string(),
      title: title.into(),
      target: target.to_string(),
      schema: schema.map(str::to_string),
      sql: String::new(),
      results: Vec::new(),
      active_result: None,
    });
    self.active_id = Some(id.clone());
    id
  }

  /// Creates a new query tab (old sidebar's "New Query" and `Ctrl-N`).
  ///
  /// Deliberately **not** deduped by db: users often need two query windows on the same
  /// database to compare results.
  pub fn open_query(&mut self, db_id: &str, sql: impl Into<String>) -> String {
    let id = self.next_tab_id();
    let index = self
      .tabs
      .iter()
      .filter(|tab| tab.kind == TabKind::Query)
      .count()
      + 1;
    self.tabs.push(Tab {
      id: id.clone(),
      kind: TabKind::Query,
      db_id: db_id.to_string(),
      title: TabTitle::Query(index),
      target: String::new(),
      schema: None,
      sql: sql.into(),
      results: Vec::new(),
      active_result: None,
    });
    self.active_id = Some(id.clone());
    id
  }

  pub fn tab(&self, id: &str) -> Option<&Tab> {
    self.tabs.iter().find(|tab| tab.id == id)
  }

  pub fn tab_mut(&mut self, id: &str) -> Option<&mut Tab> {
    self.tabs.iter_mut().find(|tab| tab.id == id)
  }

  /// Appends a result sub-tab, activates it, and returns its id.
  pub fn push_result(&mut self, tab_id: &str, sql: &str, has_limit: bool) -> Option<String> {
    let tab = self.tab_mut(tab_id)?;
    let seq = tab.results.len() + 1;
    let id = format!("{tab_id}@r{seq}");
    tab.results.push(QueryResultTab {
      id: id.clone(),
      seq,
      sql: sql.to_string(),
      has_limit,
    });
    tab.active_result = Some(id.clone());
    Some(id)
  }

  /// Overwrites an existing result with new SQL (old "re-run in the same sub-tab").
  pub fn replace_result(&mut self, tab_id: &str, result_id: &str, sql: &str, has_limit: bool) {
    if let Some(tab) = self.tab_mut(tab_id)
      && let Some(result) = tab.results.iter_mut().find(|r| r.id == result_id)
    {
      result.sql = sql.to_string();
      result.has_limit = has_limit;
      tab.active_result = Some(result_id.to_string());
    }
  }

  pub fn close_result(&mut self, tab_id: &str, result_id: &str) {
    let Some(tab) = self.tab_mut(tab_id) else {
      return;
    };
    let Some(index) = tab.results.iter().position(|r| r.id == result_id) else {
      return;
    };
    tab.results.remove(index);
    if tab.active_result.as_deref() == Some(result_id) {
      let next = index
        .checked_sub(1)
        .and_then(|i| tab.results.get(i))
        .or_else(|| tab.results.get(index));
      tab.active_result = next.map(|r| r.id.clone());
    }
  }

  pub fn active_result(&self, tab_id: &str) -> Option<&QueryResultTab> {
    let tab = self.tab(tab_id)?;
    let id = tab.active_result.as_ref()?;
    tab.results.iter().find(|r| &r.id == id)
  }

  /// Moves a tab (old drag reordering). `to` is the target index, clamped to the end.
  ///
  /// Returns whether anything changed, so callers can decide whether to `cx.notify()`.
  pub fn move_tab(&mut self, id: &str, to: usize) -> bool {
    let Some(from) = self.tabs.iter().position(|tab| tab.id == id) else {
      return false;
    };
    let to = to.min(self.tabs.len().saturating_sub(1));
    if from == to {
      return false;
    }
    let tab = self.tabs.remove(from);
    self.tabs.insert(to, tab);
    true
  }

  pub fn close(&mut self, id: &str) {
    let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
      return;
    };
    self.tabs.remove(index);

    if self.active_id.as_deref() == Some(id) {
      // Same as the old version: prefer the left neighbour, otherwise the right.
      let next = index
        .checked_sub(1)
        .and_then(|i| self.tabs.get(i))
        .or_else(|| self.tabs.get(index));
      self.active_id = next.map(|tab| tab.id.clone());
    }
  }
}

/// Severity of a notification; drives the icon and its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
  Info,
  Success,
  Warning,
  Error,
}

/// What a notice says, stored structurally rather than as a finished sentence (design 0006 §6).
///
/// The notice centre keeps up to 50 entries and they outlive a language switch: holding the
/// rendered Chinese text would leave a half-translated panel behind for the rest of the
/// session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeBody {
  /// `heading: detail`, where `detail` is engine/OS text and stays untranslated.
  Failed { title: Text, detail: String },
  /// A whole sentence from the catalogue.
  Sentence(Text),
}

impl NoticeBody {
  /// A failure that carries its own heading.
  pub fn failed(title: Text, err: &ServiceError, locale: Locale) -> Self {
    Self::Failed {
      title,
      detail: err.detail(locale).into_owned(),
    }
  }

  /// Any error, with the heading the service layer suggests.
  ///
  /// Validation failures are a complete sentence already ("CSV path is required"), so they are
  /// not wrapped in a heading - that is how the dialog used to show them.
  pub fn from_error(err: &ServiceError, locale: Locale) -> Self {
    match err {
      ServiceError::InvalidInput(input) => Self::Sentence(input.text()),
      _ => Self::Failed {
        title: err.title(),
        detail: err.detail(locale).into_owned(),
      },
    }
  }

  pub fn sentence(key: Text) -> Self {
    Self::Sentence(key)
  }

  pub fn text(&self, locale: Locale) -> String {
    match self {
      Self::Failed { title, detail } => locale.labelled(*title, detail),
      Self::Sentence(key) => locale.text(*key).to_string(),
    }
  }
}

/// One entry in the notification centre (title-bar bell).
///
/// Runtime only: the session stores configuration, not results, so notices are not persisted.
#[derive(Debug, Clone)]
pub struct Notice {
  pub id: u64,
  pub level: NoticeLevel,
  pub body: NoticeBody,
  pub at: Instant,
}

/// The status bar's message (design 0006 §6).
///
/// Same reason as [`NoticeBody`]: the status line is on screen while the language changes, so
/// it cannot hold a finished string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusLine {
  Ready,
  /// No source is open at all.
  NoSource,
  /// An action needed a source that is not there.
  NoSourceSelected,
  SourceOpened {
    tables: usize,
  },
  SourceClosed {
    name: String,
  },
  Reading {
    name: String,
  },
  /// `heading: detail`; the heading depends on what was being attempted.
  Failed {
    title: Text,
    detail: String,
  },
  Exported {
    path: String,
    millis: u128,
  },
}

impl StatusLine {
  /// A failure carrying the caller's heading (`OpenFailed`, `ExportFailed`, …).
  pub fn failed(title: Text, err: &ServiceError, locale: Locale) -> Self {
    Self::Failed {
      title,
      detail: err.detail(locale).into_owned(),
    }
  }

  pub fn text(&self, locale: Locale) -> String {
    match self {
      Self::Ready => locale.text(Text::Ready).to_string(),
      Self::NoSource => locale.text(Text::NoSource).to_string(),
      Self::NoSourceSelected => locale.text(Text::OpenSourceFirst).to_string(),
      Self::SourceOpened { tables } => locale.source_opened(*tables),
      Self::SourceClosed { name } => locale.source_closed(name),
      Self::Reading { name } => locale.reading(name),
      Self::Failed { title, detail } => locale.labelled(*title, detail),
      Self::Exported { path, millis } => locale.exported(path, *millis),
    }
  }
}

/// Keep a bounded history; the panel shows the newest first.
const MAX_NOTICES: usize = 50;

/// Global app state. Views hold its `Entity` handle instead of copying it.
pub struct AppState {
  pub db_list: DbList,
  pub tabs: TabManager,
  pub settings: AppSettings,
  pub settings_service: SettingsService,
  pub service: Arc<DbService>,
  /// Resolved UI language (design 0006).
  ///
  /// The single owner: no global `set_locale`, so tests can run in parallel and a second
  /// window could speak another language. Views read it and pass it to the catalogue.
  pub locale: Locale,
  /// Table-data cache: `db_id::target -> loaded result`, avoiding re-query on tab switch.
  pub cache: HashMap<String, Arc<crate::table_data::TableData>>,
  /// Current status-bar message, kept structural so it can be re-rendered on a language switch.
  pub status: StatusLine,
  /// Newest first.
  pub notices: Vec<Notice>,
  /// Executed statements, newest first (design 0008).
  ///
  /// Not part of `settings`: it lives in its own `folio_execute_history.json` beside the
  /// executable and is written after every run, so a SQL statement never ends up in the
  /// hand-editable configuration file.
  pub history: Vec<HistoryEntry>,
  history_service: HistoryService,
  next_notice_id: u64,
  last_read_id: u64,
}

impl AppState {
  pub fn new(cx: &mut Context<Self>) -> Self {
    Self::with_history(
      SettingsService::with_default_path(),
      HistoryService::in_app_dir(),
      cx,
    )
  }

  /// Same, with the settings file chosen by the caller.
  ///
  /// Exists so the startup language can be tested against a known file instead of the
  /// developer's own `settings.json`. History follows the settings folder here (a temp dir in
  /// tests) rather than the running binary's folder, which would be `target/debug`.
  pub fn with_settings_service(settings_service: SettingsService, cx: &mut Context<Self>) -> Self {
    let dir = settings_service
      .path()
      .parent()
      .map(std::path::Path::to_path_buf)
      .unwrap_or_else(|| std::path::PathBuf::from("."));
    Self::with_history(settings_service, HistoryService::in_dir(&dir), cx)
  }

  /// The real constructor: settings, plus wherever history is supposed to live.
  fn with_history(
    settings_service: SettingsService,
    history_service: HistoryService,
    _cx: &mut Context<Self>,
  ) -> Self {
    let settings = settings_service.load();
    // Resolve once: "follow system" is a startup decision, not a per-frame query (design §9).
    let locale = settings.language.resolve();
    let history = history_service.load();

    Self {
      db_list: DbList::new(),
      tabs: TabManager::new(),
      settings,
      settings_service,
      service: Arc::new(DbService::new()),
      locale,
      cache: HashMap::new(),
      status: StatusLine::Ready,
      notices: Vec::new(),
      history,
      history_service,
      next_notice_id: 0,
      last_read_id: 0,
    }
  }

  /// Record one finished run (design 0008), newest first, then write the history file.
  ///
  /// Persisting after every run - rather than only on quit - is what makes the list survive a
  /// crash or a kill from the task manager. The file is capped at
  /// [`app_service::HISTORY_LIMIT`] entries, so this stays a ~100 KB write.
  pub fn record_history(&mut self, entry: HistoryEntry, cx: &mut Context<Self>) {
    app_service::history::push(&mut self.history, entry);
    if let Err(err) = self.history_service.save(&self.history) {
      log::warn!("保存执行历史失败: {err}");
    }
    cx.notify();
  }

  /// Where history is stored; the sidebar shows it in a tooltip and tests read it.
  pub fn history_path(&self) -> &std::path::Path {
    self.history_service.path()
  }

  /// Drop every recorded run and rewrite the file (the confirmation lives in the UI).
  pub fn clear_history(&mut self, cx: &mut Context<Self>) {
    self.history.clear();
    if let Err(err) = self.history_service.save(&self.history) {
      log::warn!("清空执行历史失败: {err}");
    }
    cx.notify();
  }

  /// Write every statement to `folio_history_<timestamp>.sql`, in the same folder as the
  /// history file (the executable's own directory).
  ///
  /// A fixed sibling of the binary rather than a save dialog: the export is a whole-session
  /// dump with no per-run options, the status bar states where it landed, and putting it next
  /// to the app means the user can find it without hunting through `%APPDATA%`.
  /// The timestamp keeps consecutive exports from overwriting each other.
  pub fn export_history(&self) -> std::io::Result<std::path::PathBuf> {
    let dir = self
      .history_service
      .path()
      .parent()
      .map(std::path::Path::to_path_buf)
      .unwrap_or_else(HistoryService::app_dir);
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let path = dir.join(format!("folio_history_{stamp}.sql"));
    std::fs::write(&path, crate::format::history_to_sql(&self.history))?;
    Ok(path)
  }

  pub fn set_status(&mut self, status: StatusLine, cx: &mut Context<Self>) {
    self.status = status;
    cx.notify();
  }

  /// Append a notification and return its id; the root view turns new ids into toasts.
  pub fn push_notice(&mut self, level: NoticeLevel, body: NoticeBody) -> u64 {
    self.next_notice_id = self.next_notice_id.saturating_add(1);
    let id = self.next_notice_id;
    self.notices.insert(
      0,
      Notice {
        id,
        level,
        body,
        at: Instant::now(),
      },
    );
    self.notices.truncate(MAX_NOTICES);
    id
  }

  /// Shorthand for the common case: an error notice phrased by the service layer.
  pub fn push_error(&mut self, err: &ServiceError) -> u64 {
    let body = NoticeBody::from_error(err, self.locale);
    self.push_notice(NoticeLevel::Error, body)
  }

  /// Highest issued id; the root compares it with its own cursor to spot new notices.
  pub fn latest_notice_id(&self) -> u64 {
    self.next_notice_id
  }

  pub fn unread_notices(&self) -> usize {
    self
      .notices
      .iter()
      .filter(|notice| notice.id > self.last_read_id)
      .count()
  }

  pub fn mark_notices_read(&mut self) {
    if let Some(notice) = self.notices.first() {
      self.last_read_id = self.last_read_id.max(notice.id);
    }
  }

  pub fn clear_notices(&mut self) {
    self.notices.clear();
    self.last_read_id = self.next_notice_id;
  }

  /// Opens and activates a data source. Returns the data-source id.
  pub fn open_source(&mut self, payload: DialectPayload, cx: &mut Context<Self>) -> String {
    if let Some(existing) = self.db_list.find_by_payload(&payload) {
      let id = existing.id.clone();
      self.db_list.activate(&id);
      cx.notify();
      return id;
    }

    let display_name = payload
      .path
      .as_deref()
      .map(|path| {
        std::path::Path::new(path)
          .file_name()
          .map(|name| name.to_string_lossy().to_string())
          .unwrap_or_else(|| path.to_string())
      })
      .unwrap_or_else(|| payload.dialect.clone());

    let id = self.db_list.new_id();
    self.db_list.add(DatabaseEntry {
      id: id.clone(),
      payload,
      display_name,
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    });
    cx.notify();
    id
  }

  /// Persists settings. A write failure is only logged-the user can keep working, losing it
  /// on restart.
  pub fn save_settings(&mut self, cx: &mut Context<Self>) {
    if let Err(err) = self.settings_service.save(&self.settings) {
      log::error!("保存设置失败: {err}");
      self.status = StatusLine::failed(Text::SettingsSaveFailed, &err, self.locale);
    }
    cx.notify();
  }

  /// Switch the UI language and persist the choice.
  ///
  /// A failed write is logged only: the window keeps the language the user just picked, and
  /// the next successful save will write it. Reverting the UI under the user's cursor would be
  /// worse than starting in the old language once.
  pub fn set_language(&mut self, preference: LanguagePreference, cx: &mut Context<Self>) {
    self.settings.language = preference;
    self.locale = preference.resolve();
    if let Err(err) = self.settings_service.save(&self.settings) {
      log::warn!("保存语言失败: {err}");
    }
    cx.notify();
  }

  /// Persist the theme choice. The palette itself is applied by the view, which is the only
  /// layer that has the window (`theme::apply` needs one).
  pub fn set_theme(&mut self, preference: ThemePreference, cx: &mut Context<Self>) {
    self.settings.theme = preference;
    if let Err(err) = self.settings_service.save(&self.settings) {
      log::warn!("保存主题失败: {err}");
    }
    cx.notify();
  }

  /// Store the width the user dragged the sidebar to.
  ///
  /// Called once per drag, when the divider is released, so one settings write per gesture is
  /// fine. The width is clamped here rather than only in the view: it also arrives from the
  /// settings file, which users edit by hand.
  pub fn set_sidebar_width(&mut self, width: f32, cx: &mut Context<Self>) {
    let width = clamp_sidebar_width(width);
    if (self.settings.sidebar_width - width).abs() < 0.5 {
      return;
    }
    self.settings.sidebar_width = width;
    if let Err(err) = self.settings_service.save(&self.settings) {
      log::warn!("保存侧栏宽度失败: {err}");
    }
    cx.notify();
  }

  /// Writes the current session (sources + tabs) into the settings file.
  ///
  /// Unlike [`Self::save_settings`]: sessions are written frequently (switching or closing a
  /// tab triggers it), so (1) nothing is written when unchanged, (2) failures are only
  /// logged and never interrupt the user.
  pub fn persist_session(&mut self) {
    let snapshot = session_snapshot(&self.db_list, &self.tabs);
    if snapshot == self.settings.session {
      return;
    }
    self.settings.session = snapshot;
    if let Err(err) = self.settings_service.save(&self.settings) {
      log::warn!("保存会话失败: {err}");
    }
  }

  pub fn cache_key(db_id: &str, target: &str) -> String {
    format!("{db_id}::{target}")
  }

  /// Completion material for a data source (empty material when no database is open).
  pub fn completion_for(&self, db_id: &str) -> app_service::sql_completion::SqlCompletion {
    self
      .db_list
      .entry(db_id)
      .map(DatabaseEntry::completion_meta)
      .unwrap_or_default()
  }
}

/// Minimum width at which the source tree still works: the search box plus one indent level of
/// `main > table > column` rows stays legible.
pub const SIDEBAR_MIN_WIDTH: f32 = 200.;

/// Ceiling for the split: the tree stays visibly subordinate to the work area (roughly a
/// third of the default 1200 px window), which is also where long table names stop being the
/// reason to widen it.
pub const SIDEBAR_MAX_WIDTH: f32 = 520.;

/// Clamp a sidebar width into the range `[SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH]`.
///
/// Both callers (the divider drag and the render of a restored session) can hand in nonsense:
/// the value comes from `settings.json`, which users edit. A non-finite width would reach
/// `px()` and collapse the shell, so it falls back to the default instead.
pub fn clamp_sidebar_width(width: f32) -> f32 {
  if !width.is_finite() {
    return DEFAULT_SIDEBAR_WIDTH;
  }
  width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
}

/// Work area keeps at least this much, whatever the window width.
pub const CONTENT_MIN_WIDTH: f32 = 360.;

/// [`clamp_sidebar_width`], further capped so the divider stays inside the window.
///
/// A width chosen in a wide window must not survive into a narrow one: at 520 px in a 400 px
/// window the divider itself would be off-screen, and there would be no way to drag it back.
/// `shell_width` is the width the sidebar and the work area share.
pub fn fit_sidebar_width(width: f32, shell_width: f32) -> f32 {
  let width = clamp_sidebar_width(width);
  if !shell_width.is_finite() {
    return width;
  }
  width.min((shell_width - CONTENT_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH))
}

/// Compresses UI state into a persistable session.
///
/// Tabs use the "data-source index" rather than `db_id`: `db_id` is a runtime identifier
/// generated in open order; sources are renumbered after restart, so only the index
/// matches the restored order.
/// Tabs whose source cannot be found are dropped-leftover tabs of a closed source should
/// not be restored anyway.
pub fn session_snapshot(db_list: &DbList, tab_manager: &TabManager) -> SessionState {
  let source_of = |db_id: &str| db_list.items.iter().position(|entry| entry.id == db_id);

  let mut tab_remap: Vec<Option<usize>> = Vec::with_capacity(tab_manager.tabs.len());
  let mut tabs: Vec<SessionTab> = Vec::with_capacity(tab_manager.tabs.len());

  for tab in &tab_manager.tabs {
    match source_of(&tab.db_id) {
      Some(source) => {
        tab_remap.push(Some(tabs.len()));
        tabs.push(SessionTab {
          kind: match tab.kind {
            TabKind::Query => SessionTabKind::Query,
            // Structure tabs (`schema.*`) are restored as table tabs: re-run the same table
            // expression.
            TabKind::Table | TabKind::Schema => SessionTabKind::Table,
          },
          source,
          target: tab.target.clone(),
          schema: tab.schema.clone(),
          display_name: tab.title.persisted(),
          sql: tab.sql.clone(),
        });
      }
      None => tab_remap.push(None),
    }
  }

  let active_tab = tab_manager
    .active_id
    .as_deref()
    .and_then(|id| tab_manager.tabs.iter().position(|tab| tab.id == id))
    .and_then(|index| tab_remap.get(index).copied().flatten());

  SessionState {
    sources: db_list
      .items
      .iter()
      .map(|entry| entry.payload.clone())
      .collect(),
    active_source: db_list.active_id.as_deref().and_then(source_of),
    tabs,
    active_tab,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn db_list_dedupes_same_payload() {
    let mut list = DbList::new();
    let payload = DialectPayload::duckdb("/tmp/a.duckdb");
    assert!(list.add(DatabaseEntry {
      id: "db-1".into(),
      payload: payload.clone(),
      display_name: "a".into(),
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    }));
    assert!(!list.add(DatabaseEntry {
      id: "db-2".into(),
      payload,
      display_name: "a".into(),
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    }));
    assert_eq!(list.items.len(), 1);
  }

  #[test]
  fn removing_active_db_falls_back_to_first() {
    let mut list = DbList::new();
    for (id, path) in [("db-1", "/a"), ("db-2", "/b")] {
      list.add(DatabaseEntry {
        id: id.into(),
        payload: DialectPayload::folder(path),
        display_name: id.into(),
        tree: None,
        schema_map: Arc::new(SchemaMap::new()),
        default_database: None,
      });
    }
    list.activate("db-2");
    list.remove("db-2");
    assert_eq!(list.active_id.as_deref(), Some("db-1"));
  }

  /// After closing a middle data source and opening a new one, the id must not collide with
  /// an entry that still exists.
  #[test]
  fn source_ids_stay_unique_after_removal() {
    let mut list = DbList::new();
    let a = list.new_id();
    let b = list.new_id();
    assert_ne!(a, b);

    list.add(DatabaseEntry {
      id: a.clone(),
      payload: DialectPayload::folder("/a"),
      display_name: "a".into(),
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    });
    list.add(DatabaseEntry {
      id: b.clone(),
      payload: DialectPayload::folder("/b"),
      display_name: "b".into(),
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    });

    list.remove(&a);
    let c = list.new_id();
    assert_ne!(c, b, "关掉 a 后新 id 不能退回到 b 的编号");
    assert!(list.items.iter().all(|entry| entry.id != c));
  }

  #[test]
  fn tab_manager_reuses_tab_for_same_table() {
    let mut tabs = TabManager::new();
    let first = tabs.open_table("db-1", "main.t", None, "t");
    let second = tabs.open_table("db-1", "main.t", None, "t");
    assert_eq!(first, second);
    assert_eq!(tabs.tabs.len(), 1);
  }

  #[test]
  fn closing_tab_activates_left_neighbour() {
    let mut tabs = TabManager::new();
    let a = tabs.open_table("db-1", "a", None, "a");
    let b = tabs.open_table("db-1", "b", None, "b");
    tabs.close(&b);
    assert_eq!(tabs.active_id.as_deref(), Some(a.as_str()));
  }

  /// The startup language is whatever the settings file says - the one line that wires the
  /// preference to the window, and the only one a compiler cannot check for us.
  #[gpui_kit::test]
  fn the_starting_language_comes_from_the_settings_file(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().expect("临时目录");
    let service = SettingsService::at(dir.path().join("settings.json"));
    service
      .save(&AppSettings {
        language: LanguagePreference::En,
        ..AppSettings::default()
      })
      .expect("写入设置");

    let state = cx.update(|cx| cx.new(|cx| AppState::with_settings_service(service, cx)));
    let locale = cx.update(|cx| state.read(cx).locale);
    assert_eq!(locale, Locale::En);
    // The status line follows it without being rebuilt: it is stored as a shape.
    let status = cx.update(|cx| state.read(cx).status.clone());
    assert_eq!(status.text(locale), "Ready");
  }

  /// A finished run lands in the history file (temp folder in this test), newest first.
  ///
  /// The point of the test is the wiring, not the file format (`app-service` covers that):
  /// recording through `AppState` has to reach disk, or the panel forgets everything on restart.
  #[gpui_kit::test]
  fn a_recorded_run_reaches_the_history_file(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().expect("临时目录");
    let settings_path = dir.path().join("settings.json");
    let state = cx.update(|cx| {
      cx.new(|cx| AppState::with_settings_service(SettingsService::at(&settings_path), cx))
    });

    cx.update(|cx| {
      state.update(cx, |state, cx| {
        state.record_history(
          HistoryEntry {
            sql: "select 1".into(),
            source: Some("/data/a.duckdb".into()),
            at_ms: 1_700_000_000_000,
            elapsed_ms: 12,
            rows: 1,
            ok: true,
          },
          cx,
        );
        state.record_history(
          HistoryEntry {
            sql: "update orders set x = 1".into(),
            at_ms: 1_700_000_001_000,
            ok: false,
            ..HistoryEntry::default()
          },
          cx,
        );
      });
    });

    let sqls = cx.update(|cx| {
      state
        .read(cx)
        .history
        .iter()
        .map(|entry| entry.sql.clone())
        .collect::<Vec<_>>()
    });
    assert_eq!(sqls, vec!["update orders set x = 1", "select 1"]);

    let reloaded = app_service::HistoryService::in_dir(dir.path()).load();
    assert_eq!(reloaded.len(), 2, "每次执行都要落盘, 崩溃才不丢历史");
    assert!(!reloaded[0].ok, "失败记录也保留");
  }

  /// A switch updates the resolved locale *and* the persisted preference: the menu writes
  /// through, so a restart keeps the choice even if nothing else is saved afterwards.
  #[gpui_kit::test]
  fn set_language_updates_locale_and_preference(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().expect("临时目录");
    let service = SettingsService::at(dir.path().join("settings.json"));
    let state = cx.update(|cx| cx.new(|cx| AppState::with_settings_service(service.clone(), cx)));

    cx.update(|cx| {
      state.update(cx, |state, cx| {
        state.set_language(LanguagePreference::En, cx)
      });
    });

    let locale = cx.update(|cx| state.read(cx).locale);
    let language = cx.update(|cx| state.read(cx).settings.language);
    assert_eq!(locale, Locale::En);
    assert_eq!(language, LanguagePreference::En);
    assert_eq!(service.load().language, LanguagePreference::En);
  }

  #[test]
  fn cache_key_is_stable() {
    assert_eq!(AppState::cache_key("db-1", "t"), "db-1::t");
  }

  /// The split's two callers both go through `clamp_sidebar_width`, so the range and the
  /// hand-edited-file case are pinned once, here.
  #[test]
  fn the_sidebar_split_stays_inside_its_range() {
    assert_eq!(clamp_sidebar_width(380.), 380.);
    assert_eq!(
      clamp_sidebar_width(20.),
      SIDEBAR_MIN_WIDTH,
      "拖到最窄时侧栏仍然要放得下搜索框和一级缩进"
    );
    assert_eq!(
      clamp_sidebar_width(2000.),
      SIDEBAR_MAX_WIDTH,
      "侧栏不能宽过工作区, 上限固定"
    );
    assert_eq!(
      clamp_sidebar_width(f32::NAN),
      DEFAULT_SIDEBAR_WIDTH,
      "settings.json 被手改成 NaN 时不能把布局算塌"
    );
  }

  /// A width chosen in a wide window must not put the divider outside a narrow one.
  #[test]
  fn a_restored_split_leaves_the_work_area_usable() {
    assert_eq!(fit_sidebar_width(380., 1920.), 380.);
    assert_eq!(
      fit_sidebar_width(SIDEBAR_MAX_WIDTH, 600.),
      600. - CONTENT_MIN_WIDTH,
      "窗口变窄时侧栏要收回, 否则分隔线会跑到窗口外拖不回来"
    );
    assert_eq!(
      fit_sidebar_width(SIDEBAR_MAX_WIDTH, 300.),
      SIDEBAR_MIN_WIDTH,
      "窗口比最小内容还窄时也不能把侧栏算成负数"
    );
  }

  /// Non-duckdb sources offer their file paths for the quote trigger; DuckDB sources offer none.
  #[test]
  fn completion_paths_depend_on_the_dialect() {
    let single = DatabaseEntry {
      id: "db-1".into(),
      payload: DialectPayload::file("C:\\data\\a.csv"),
      display_name: "a.csv".into(),
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    };
    assert_eq!(single.completion_meta().files, vec!["C:/data/a.csv"]);

    let mut folder_map = SchemaMap::new();
    folder_map.insert(
      String::new(),
      BTreeMap::from([
        ("./a.csv".to_string(), Vec::new()),
        ("./sub/b.parquet".to_string(), Vec::new()),
      ]),
    );
    let folder = DatabaseEntry {
      id: "db-2".into(),
      payload: DialectPayload::folder("C:\\data"),
      display_name: "data".into(),
      tree: None,
      schema_map: Arc::new(folder_map),
      default_database: None,
    };
    let mut files = folder.completion_meta().files;
    files.sort();
    assert_eq!(
      files,
      vec!["C:/data/a.csv", "C:/data/sub/b.parquet"],
      "文件夹数据源要把相对路径拼成完整路径"
    );

    let database = DatabaseEntry {
      id: "db-3".into(),
      payload: DialectPayload::duckdb("C:\\x.duckdb"),
      display_name: "x.duckdb".into(),
      tree: None,
      schema_map: Arc::new(SchemaMap::new()),
      default_database: None,
    };
    assert!(
      database.completion_meta().files.is_empty(),
      "duckdb 数据源不该提供文件路径"
    );
  }

  /// P2-6 drag reordering: the target index `on_drop` receives is "the target tab's current
  /// position", so `move_tab` means "move this element to that index". When the target
  /// is to the right, removing shifts it left by one; this assertion pins that semantic.
  #[test]
  fn moving_tab_lands_on_target_index_in_both_directions() {
    let mut tabs = TabManager::new();
    let a = tabs.open_table("db-1", "a", None, "a");
    let b = tabs.open_table("db-1", "b", None, "b");
    let c = tabs.open_table("db-1", "c", None, "c");
    assert_eq!(order(&tabs), vec![a.clone(), b.clone(), c.clone()]);

    // Drag c (index 2) to b (index 1): result a, c, b.
    assert!(tabs.move_tab(&c, 1));
    assert_eq!(order(&tabs), vec![a.clone(), c.clone(), b.clone()]);

    // Drag a (index 0) to b's position (index 2): result c, b, a.
    assert!(tabs.move_tab(&a, 2));
    assert_eq!(order(&tabs), vec![c.clone(), b.clone(), a.clone()]);

    // Dragging onto itself is not a change, avoiding redundant cx.notify().
    assert!(!tabs.move_tab(&c, 0));
  }

  /// Drop on the trailing blank area: target is the last index.
  #[test]
  fn dropping_on_tail_moves_to_last_slot() {
    let mut tabs = TabManager::new();
    let a = tabs.open_table("db-1", "a", None, "a");
    let b = tabs.open_table("db-1", "b", None, "b");
    let last = tabs.tabs.len() - 1;
    assert!(tabs.move_tab(&a, last));
    assert_eq!(order(&tabs), vec![b, a]);
  }

  #[test]
  fn move_tab_clamps_and_ignores_unknown_id() {
    let mut tabs = TabManager::new();
    let a = tabs.open_table("db-1", "a", None, "a");
    tabs.open_table("db-1", "b", None, "b");
    // Out-of-range index is clamped to the end, no panic.
    assert!(tabs.move_tab(&a, 99));
    assert_eq!(tabs.tabs.last().map(|t| t.id.clone()), Some(a));
    assert!(!tabs.move_tab("tab-999", 0));
  }

  fn order(tabs: &TabManager) -> Vec<String> {
    tabs.tabs.iter().map(|tab| tab.id.clone()).collect()
  }

  /// Session snapshot: tabs map to the "data-source index" rather than the runtime `db_id`,
  /// and tabs pointing at a closed source must be dropped (otherwise restore would point at
  /// the wrong database).
  #[test]
  fn session_snapshot_maps_tabs_to_source_indices() {
    let mut list = DbList::new();
    for (id, path) in [("db-1", "/a.duckdb"), ("db-2", "/b.duckdb")] {
      list.add(DatabaseEntry {
        id: id.into(),
        payload: DialectPayload::duckdb(path),
        display_name: id.into(),
        tree: None,
        schema_map: Arc::new(SchemaMap::new()),
        default_database: None,
      });
    }
    list.activate("db-2");

    let mut tab_manager = TabManager::new();
    tab_manager.open_table("db-2", "main.t", Some("main"), "t");
    let query = tab_manager.open_query("db-1", "select 1");
    // Common intermediate state: the source was removed but its tab still exists.
    tab_manager.open_table("db-9", "main.x", None, "x");
    tab_manager.active_id = Some(query);

    let session = session_snapshot(&list, &tab_manager);

    assert_eq!(session.sources.len(), 2);
    assert_eq!(session.active_source, Some(1));
    assert_eq!(session.tabs.len(), 2, "指向 db-9 的标签应被丢弃");
    assert_eq!(session.tabs[0].source, 1);
    assert_eq!(session.tabs[0].target, "main.t");
    assert_eq!(session.tabs[0].schema.as_deref(), Some("main"));
    assert_eq!(session.tabs[1].kind, SessionTabKind::Query);
    assert_eq!(session.tabs[1].source, 0);
    assert_eq!(session.tabs[1].sql, "select 1");
    assert_eq!(session.active_tab, Some(1));
  }

  /// The status bar is on screen while the language changes, so it stores a shape, not a
  /// sentence (design 0006 §6).
  #[test]
  fn the_status_line_is_rendered_through_the_locale() {
    let opened = StatusLine::SourceOpened { tables: 3 };
    assert_eq!(opened.text(Locale::ZhHans), "已打开 · 3 张表");
    assert_eq!(opened.text(Locale::En), "Opened · 3 tables");

    let closed = StatusLine::SourceClosed {
      name: "a.duckdb".into(),
    };
    assert_eq!(closed.text(Locale::ZhHans), "已关闭 a.duckdb");
    assert_eq!(closed.text(Locale::En), "Closed a.duckdb");
  }

  /// Same reason: the notice centre keeps up to 50 entries across a language switch.
  #[test]
  fn a_notice_body_can_be_re_rendered_in_either_language() {
    let body = NoticeBody::Sentence(Text::EmptyPath);
    assert_eq!(body.text(Locale::ZhHans), "文件路径不能为空");
    assert_eq!(body.text(Locale::En), "File path is required");

    let failed = NoticeBody::Failed {
      title: Text::CsvImportFailed,
      detail: "Parser Error".into(),
    };
    assert_eq!(failed.text(Locale::ZhHans), "CSV 导入失败: Parser Error");
    assert_eq!(failed.text(Locale::En), "CSV import failed: Parser Error");
  }

  /// Numbered tab titles are generated at render time, so the persisted session never carries
  /// a Chinese sentence into an English UI.
  #[test]
  fn numbered_titles_are_not_persisted() {
    assert_eq!(TabTitle::Query(2).persisted(), "");
    assert_eq!(TabTitle::Result(1).persisted(), "");
    assert_eq!(TabTitle::Name("users".into()).persisted(), "users");
  }

  /// With no data source open, the snapshot is empty-the startup flow uses this to skip
  /// restore.
  #[test]
  fn empty_session_snapshot_is_empty() {
    let session = session_snapshot(&DbList::new(), &TabManager::new());
    assert!(session.is_empty());
    assert_eq!(session.active_source, None);
    assert_eq!(session.active_tab, None);
  }
}
