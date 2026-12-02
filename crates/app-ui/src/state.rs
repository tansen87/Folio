//! 应用级状态：把迁移前的多个 zustand store 收敛成少量 `Entity`（§5.3）。
//!
//! 迁移前的状态分层是 10 个 store 文件 + jotai atom 派生。GPUI 没有 reducer，
//! 状态就是结构体字段，改动后 `cx.notify()`。这里按「域」拆分，避免出现
//! 一个巨型结构体：
//!
//! | 迁移前 | 现在 |
//! | --- | --- |
//! | `stores/dbList.ts` | [`DbList`] |
//! | `stores/tabs.ts` | [`TabManager`] |
//! | `stores/setting.ts` | `app_service::settings::AppSettings` |
//! | `stores/notifications.ts` | Kit 的内置通知列表（历史列表 P3 再做） |
//!
//! **刻意不做的事**：不为 `transpose` / `cross` 建字段（§5.5 明确删除这两个
//! 功能，状态也不进新模型）。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use app_service::DbService;
use app_service::dialect::DialectPayload;
use app_service::settings::{
  AppSettings, SessionState, SessionTab, SessionTabKind, SettingsService,
};
use gpui_kit::prelude::*;

use crate::tree_data::DbTree;

/// 一个已打开的数据源。
#[derive(Debug, Clone)]
pub struct DatabaseEntry {
  pub id: String,
  pub payload: DialectPayload,
  pub display_name: String,
  /// 树形结构；打开后异步加载。
  pub tree: Option<Arc<DbTree>>,
  /// `schema -> table -> columns`，补全与 schema 视图的数据源。
  /// 对应旧版 `DBType.meta`（由 `get_db` + `all_columns` 一并生成）。
  pub schema_map: Arc<SchemaMap>,
  /// 默认库名，旧版 `DBType.defaultDatabase`。
  pub default_database: Option<String>,
}

/// 补全与结构视图用的表结构索引。
///
/// 与旧版 `meta` 同构：`Record<schema, Record<table, {name, type}[]>>`。
/// 用 `BTreeMap` 是为了让补全的候选顺序稳定（同一份数据每次给出同样的列表，
/// 否则测试与「补全项顺序」的用户预期都会漂移）。
pub type SchemaMap = BTreeMap<String, BTreeMap<String, Vec<(String, String)>>>;

impl DatabaseEntry {
  /// 把结构索引转成 `app-service` 的补全素材。
  pub fn completion_meta(&self) -> app_service::sql_completion::SqlCompletion {
    let mut meta = app_service::sql_completion::SqlCompletion::new((*self.schema_map).clone());
    if let Some(default) = self.default_database.clone() {
      meta = meta.with_default_database(default);
    }
    meta
  }
}

/// 侧栏顶部的数据源列表（对应旧的 `dbList` store）。
pub struct DbList {
  pub items: Vec<DatabaseEntry>,
  pub active_id: Option<String>,
  /// 数据源 id 的自增计数器。
  ///
  /// 早先用 `items.len() + 1` 生成 id，一旦支持关闭数据源就会撞车：
  /// 打开 A、B 后关掉 A，再打开 C 会得到 `db-2`——与 B 重复，标签与缓存
  /// 全会指错库。计数器只增不减，id 永远唯一。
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

  /// 生成一个新的数据源 id。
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

  /// 按 payload 查找已有数据源（同一路径不重复打开）。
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

/// 标签页类型，对应旧的 `TabContextType` 联合类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabKind {
  /// 表数据视图。
  Table,
  /// Schema 列表（P3 才有独立视图，P1 用同一套表格渲染）。
  Schema,
  /// SQL 查询标签：左侧是编辑器，下方是若干结果子标签（旧版 editor 标签）。
  Query,
}

#[derive(Debug, Clone)]
pub struct Tab {
  pub id: String,
  pub kind: TabKind,
  pub db_id: String,
  pub display_name: String,
  /// 表名 / schema 名 / 路径，取决于 `kind`。
  pub target: String,
  pub schema: Option<String>,
  /// 查询标签的编辑内容。旧版存在 `docsAtom[id]` 里；这里跟着标签走，
  /// 关标签即释放，不需要额外的清理路径。
  pub sql: String,
  /// 查询标签的结果子标签（旧版 `SubTab.children`）。
  pub results: Vec<QueryResultTab>,
  /// 当前激活的子标签 id。
  pub active_result: Option<String>,
}

/// 查询结果子标签。每次执行 SQL 追加一个新的，与旧版
/// 「结果1 / 结果2 …」的命名一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryResultTab {
  pub id: String,
  pub display_name: String,
  pub sql: String,
  /// 是否对结果套 `limit/offset`（旧版工具栏的 limit 开关）。
  pub has_limit: bool,
}

/// 多标签页。
///
/// 迁移前的标签状态是 zustand 里一个 `Record<id, TabContextType>` + 一个
/// `ids` 数组，加 jotai 的 `splitAtom` 做派生。这里是 `Vec<Tab>`：顺序即
/// 展示顺序，重排就是移动数组元素，不需要维护两套索引。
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

  /// 打开（或聚焦）一个表标签。同一个 `db_id + target` 只保留一个标签。
  pub fn open_table(
    &mut self,
    db_id: &str,
    target: &str,
    schema: Option<&str>,
    display_name: &str,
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
      display_name: display_name.to_string(),
      target: target.to_string(),
      schema: schema.map(str::to_string),
      sql: String::new(),
      results: Vec::new(),
      active_result: None,
    });
    self.active_id = Some(id.clone());
    id
  }

  /// 新建查询标签（旧版 sidebar 的「New Query」与 `Ctrl-N`）。
  ///
  /// 刻意**不**按 db 去重：用户经常需要在同一个库上开两个查询窗口对比结果。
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
      display_name: format!("查询 {index}"),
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

  /// 追加一个结果子标签并激活它，返回子标签 id。
  pub fn push_result(&mut self, tab_id: &str, sql: &str, has_limit: bool) -> Option<String> {
    let tab = self.tab_mut(tab_id)?;
    let seq = tab.results.len() + 1;
    let id = format!("{tab_id}@r{seq}");
    tab.results.push(QueryResultTab {
      id: id.clone(),
      display_name: format!("结果 {seq}"),
      sql: sql.to_string(),
      has_limit,
    });
    tab.active_result = Some(id.clone());
    Some(id)
  }

  /// 用新的 SQL 覆盖已有结果（旧版「在同一子标签里重跑」）。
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

  /// 移动标签（旧版拖拽重排）。`to` 是目标下标，越界时夹到末尾。
  ///
  /// 返回是否真的发生了变化，便于调用方决定要不要 `cx.notify()`。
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
      // 与旧版一致：优先激活左侧邻居，没有则取右侧。
      let next = index
        .checked_sub(1)
        .and_then(|i| self.tabs.get(i))
        .or_else(|| self.tabs.get(index));
      self.active_id = next.map(|tab| tab.id.clone());
    }
  }
}

/// 全局应用状态。各视图持有它的 `Entity` 句柄，而不是各自复制一份。
pub struct AppState {
  pub db_list: DbList,
  pub tabs: TabManager,
  pub settings: AppSettings,
  pub settings_service: SettingsService,
  pub service: Arc<DbService>,
  /// 表数据缓存：`db_id::target -> 已加载结果`，避免切换标签重新查询。
  pub cache: HashMap<String, Arc<crate::table_data::TableData>>,
  /// 当前状态栏文案。
  pub status: String,
}

impl AppState {
  pub fn new(_cx: &mut Context<Self>) -> Self {
    let settings_service = SettingsService::with_default_path();
    let settings = settings_service.load();

    Self {
      db_list: DbList::new(),
      tabs: TabManager::new(),
      settings,
      settings_service,
      service: Arc::new(DbService::new()),
      cache: HashMap::new(),
      status: "就绪".into(),
    }
  }

  pub fn set_status(&mut self, status: impl Into<String>, cx: &mut Context<Self>) {
    self.status = status.into();
    cx.notify();
  }

  /// 打开数据源并激活。返回数据源 id。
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

  /// 持久化设置。写盘失败只记日志——用户仍可继续使用，只是重启后丢失。
  pub fn save_settings(&mut self, cx: &mut Context<Self>) {
    if let Err(err) = self.settings_service.save(&self.settings) {
      log::error!("保存设置失败: {err}");
      self.status = format!("保存设置失败: {err}");
    }
    cx.notify();
  }

  /// 把当前会话（数据源 + 标签）写进设置文件。
  ///
  /// 与 [`Self::save_settings`] 的差别：会话是高频写入（切标签、开关标签都会触发），
  /// 因此 (1) 内容没变就不落盘，(2) 失败只记日志，不打断用户。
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

  /// 某个数据源的补全素材（没有打开任何库时返回空素材）。
  pub fn completion_for(&self, db_id: &str) -> app_service::sql_completion::SqlCompletion {
    self
      .db_list
      .entry(db_id)
      .map(DatabaseEntry::completion_meta)
      .unwrap_or_default()
  }
}

/// 把 UI 状态压成可持久化的会话。
///
/// 标签用「数据源下标」而不是 `db_id`：`db_id` 是按打开顺序生成的运行期标识，
/// 重启后数据源会重新编号，只有下标能跟恢复后的顺序对上。
///
/// 找不到所属数据源的标签直接丢弃——数据源被关掉后残留的标签本来就不该恢复。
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
            // 结构标签（`schema.*`）按表标签恢复：重新执行一次同样的表表达式即可。
            TabKind::Table | TabKind::Schema => SessionTabKind::Table,
          },
          source,
          target: tab.target.clone(),
          schema: tab.schema.clone(),
          display_name: tab.display_name.clone(),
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

  /// 关闭中间的数据源后再打开新的，id 不能与仍然存在的条目重复。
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

  #[test]
  fn cache_key_is_stable() {
    assert_eq!(AppState::cache_key("db-1", "t"), "db-1::t");
  }

  /// P2-6 拖拽重排：`on_drop` 拿到的目标下标是「目标标签当前所在位置」，
  /// 因此 `move_tab` 的语义必须是「把这个元素挪到这个下标上」。目标在源
  /// 右侧时，删除会让目标前移一位，这条断言锁住该语义。
  #[test]
  fn moving_tab_lands_on_target_index_in_both_directions() {
    let mut tabs = TabManager::new();
    let a = tabs.open_table("db-1", "a", None, "a");
    let b = tabs.open_table("db-1", "b", None, "b");
    let c = tabs.open_table("db-1", "c", None, "c");
    assert_eq!(order(&tabs), vec![a.clone(), b.clone(), c.clone()]);

    // 拖 c（下标 2）到 b（下标 1）：结果 a, c, b。
    assert!(tabs.move_tab(&c, 1));
    assert_eq!(order(&tabs), vec![a.clone(), c.clone(), b.clone()]);

    // 拖 a（下标 0）到 b 所在位置（下标 2）：结果 c, b, a。
    assert!(tabs.move_tab(&a, 2));
    assert_eq!(order(&tabs), vec![c.clone(), b.clone(), a.clone()]);

    // 拖到自己身上不算变化，避免多余的 cx.notify()。
    assert!(!tabs.move_tab(&c, 0));
  }

  /// 拖到末尾空白处：目标是最后一个下标。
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
    // 越界下标夹到末尾，不 panic。
    assert!(tabs.move_tab(&a, 99));
    assert_eq!(tabs.tabs.last().map(|t| t.id.clone()), Some(a));
    assert!(!tabs.move_tab("tab-999", 0));
  }

  fn order(tabs: &TabManager) -> Vec<String> {
    tabs.tabs.iter().map(|tab| tab.id.clone()).collect()
  }

  /// 会话快照：标签要落到「数据源下标」而不是运行期 `db_id`，
  /// 并且指向已关闭数据源的标签必须被丢掉（否则恢复时会指向错库）。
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
    // 常见中间态：数据源被移除但标签还在。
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

  /// 没有打开任何数据源时快照为空——启动流程据此跳过恢复。
  #[test]
  fn empty_session_snapshot_is_empty() {
    let session = session_snapshot(&DbList::new(), &TabManager::new());
    assert!(session.is_empty());
    assert_eq!(session.active_source, None);
    assert_eq!(session.active_tab, None);
  }
}
