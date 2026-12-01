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

use std::collections::HashMap;
use std::sync::Arc;

use app_service::DbService;
use app_service::dialect::DialectPayload;
use app_service::settings::{AppSettings, SettingsService};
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
}

/// 侧栏顶部的数据源列表（对应旧的 `dbList` store）。
pub struct DbList {
  pub items: Vec<DatabaseEntry>,
  pub active_id: Option<String>,
}

impl DbList {
  pub fn new() -> Self {
    Self {
      items: Vec::new(),
      active_id: None,
    }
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
  /// SQL 查询视图（P2）。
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
}

/// 多标签页。P1 只需要「打开表」这一种，P2 才补新建/关闭/重排的完整交互。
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

  /// 打开（或聚焦）一个表标签。同一个 `db_id + target` 只保留一个标签。
  pub fn open_table(
    &mut self,
    db_id: &str,
    target: &str,
    schema: Option<&str>,
    display_name: &str,
  ) -> String {
    if let Some(existing) = self.tabs.iter().find(|tab| {
      tab.kind == TabKind::Table && tab.db_id == db_id && tab.target == target
    }) {
      self.active_id = Some(existing.id.clone());
      return existing.id.clone();
    }

    self.next_id += 1;
    let id = format!("tab-{}", self.next_id);
    self.tabs.push(Tab {
      id: id.clone(),
      kind: TabKind::Table,
      db_id: db_id.to_string(),
      display_name: display_name.to_string(),
      target: target.to_string(),
      schema: schema.map(str::to_string),
    });
    self.active_id = Some(id.clone());
    id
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

    let id = format!("db-{}", self.db_list.items.len() + 1);
    self.db_list.add(DatabaseEntry {
      id: id.clone(),
      payload,
      display_name,
      tree: None,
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

  pub fn cache_key(db_id: &str, target: &str) -> String {
    format!("{db_id}::{target}")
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
    }));
    assert!(!list.add(DatabaseEntry {
      id: "db-2".into(),
      payload,
      display_name: "a".into(),
      tree: None,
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
      });
    }
    list.activate("db-2");
    list.remove("db-2");
    assert_eq!(list.active_id.as_deref(), Some("db-1"));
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
}