//! 数据访问服务：迁移 `cmd.rs` 中 14 个命令的只读部分（P1-1）。
//!
//! 迁移前后的三个关键差异：
//!
//! 1. **不再是 Tauri 命令**。参数与返回值都是普通 Rust 类型，没有 IPC 编解码，
//!    `RecordBatch` 直接交给 UI 渲染。
//! 2. **`ArrowResponse` 被删除**。它存在的唯一理由是跨 IPC 传 Arrow 字节流，
//!    现在由 [`QueryResult`] 携带 `RecordBatch`。
//! 3. **连接被缓存**（§8.1）。旧实现每次命令调用都 `connect()` 一次；对
//!    `:memory:` 来说这意味着每次都是空库，对文件库则意味着反复打开句柄。
//!
//! 注意：`connector::Connection` 的 `async fn` 内部是**同步**的 DuckDB 调用
//! （§8.1.1 的实测结论）。因此这里的每个 `async fn` 都必须跑在后台线程上，
//! 由 UI 层用 `background_executor().spawn(...)` 包起来调用——**不要在
//! GPUI 主线程直接 `.await`**。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use arrow::record_batch::RecordBatch;
use connector::dialect::Connection;
use connector::types::{Metadata, RawArrowData, Title, TreeNode};

use crate::dialect::{DialectPayload, build_connection};
use crate::error::{Result, ServiceError};

/// 一次查询的结果。替代 Tauri 侧的 `ArrowResponse`。
#[derive(Debug, Clone)]
pub struct QueryResult {
  pub batch: RecordBatch,
  /// 总行数（分页时是满足条件的总行数，不是 `batch.num_rows()`）。
  pub total: usize,
  /// 实际执行的 SQL，用于工具栏展示与 P2 的导出。
  pub sql: Option<String>,
  pub titles: Option<Vec<Title>>,
  pub elapsed_ms: u128,
}

impl QueryResult {
  fn from_raw(raw: RawArrowData, elapsed_ms: u128) -> Self {
    Self {
      batch: raw.batch,
      total: raw.total,
      sql: raw.sql,
      titles: raw.titles,
      elapsed_ms,
    }
  }

  /// 空结果：列信息来自 schema，行数为 0。UI 用它渲染「查询成功但无数据」。
  pub fn empty(elapsed_ms: u128) -> Self {
    Self {
      batch: RecordBatch::new_empty(Arc::new(arrow::datatypes::Schema::empty())),
      total: 0,
      sql: None,
      titles: None,
      elapsed_ms,
    }
  }
}

/// 「最近打开的文件」列表，替代 Tauri 侧的 `State<OpenedFiles>`。
#[derive(Debug, Default)]
pub struct OpenedFiles {
  inner: Mutex<Option<Vec<String>>>,
}

impl OpenedFiles {
  pub fn get(&self) -> Vec<String> {
    self
      .inner
      .lock()
      .map(|guard| guard.clone().unwrap_or_default())
      .unwrap_or_default()
  }

  pub fn push(&self, path: impl Into<String>) {
    let path = path.into();
    if let Ok(mut guard) = self.inner.lock() {
      let list = guard.get_or_insert_with(Vec::new);
      list.retain(|item| item != &path);
      list.insert(0, path);
      list.truncate(20);
    }
  }

  pub fn clear(&self) {
    if let Ok(mut guard) = self.inner.lock() {
      *guard = None;
    }
  }
}

/// 数据访问服务。
///
/// 连接按 [`DialectPayload::key`] 缓存。缓存的是**连接对象**而不是数据库句柄：
/// `DuckDbConnection` 内部每次 `connect()` 都会新开句柄，这一点在 P1 保持原样
/// （`connector/` 属迁移范围外），缓存的意义是让 `:memory:` 之外的路径和
/// `cwd` 解析保持稳定，同时避免 UI 每次滚动都重新构造连接配置。
#[derive(Default)]
pub struct DbService {
  connections: Mutex<HashMap<String, Arc<dyn Connection>>>,
}

impl std::fmt::Debug for DbService {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    let len = self.connections.lock().map(|m| m.len()).unwrap_or(0);
    f.debug_struct("DbService")
      .field("cached_connections", &len)
      .finish()
  }
}

impl DbService {
  pub fn new() -> Self {
    Self::default()
  }

  /// 取（或建）连接。方法本身不做 IO，只查表/插表。
  pub fn connection(&self, payload: &DialectPayload) -> Result<Arc<dyn Connection>> {
    let key = payload.key();

    if let Ok(cache) = self.connections.lock()
      && let Some(conn) = cache.get(&key)
    {
      return Ok(conn.clone());
    }

    let conn = build_connection(payload)?;
    if let Ok(mut cache) = self.connections.lock() {
      cache.insert(key, conn.clone());
    }
    Ok(conn)
  }

  /// 丢弃某个数据源的缓存连接（关闭文件后调用）。
  pub fn evict(&self, payload: &DialectPayload) {
    if let Ok(mut cache) = self.connections.lock() {
      cache.remove(&payload.key());
    }
  }

  pub fn cached_count(&self) -> usize {
    self.connections.lock().map(|m| m.len()).unwrap_or(0)
  }

  // ---------------------------------------------------------------- 查询

  /// 迁移 `query`。
  pub async fn query(
    &self,
    sql: String,
    limit: usize,
    offset: usize,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .query(&sql, limit, offset)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// 迁移 `paging_query`：把 `limit/offset` 推进 SQL 并额外取总行数。
  pub async fn paging_query(
    &self,
    sql: String,
    limit: usize,
    offset: usize,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .paging_query(&sql, Some(limit), Some(offset))
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// 迁移 `query_table`。`order_by` / `where_sql` 为空串表示不过滤、不排序。
  pub async fn query_table(
    &self,
    table: &str,
    limit: usize,
    offset: usize,
    where_sql: &str,
    order_by: &str,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .query_table(table, limit, offset, where_sql, order_by)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// 迁移 `table_row_count`。
  pub async fn table_row_count(
    &self,
    table: &str,
    condition: &str,
    payload: &DialectPayload,
  ) -> Result<usize> {
    let conn = self.connection(payload)?;
    conn.table_row_count(table, condition)
      .await
      .map_err(ServiceError::query)
  }

  /// 迁移 `find`（文件夹 / 文件的全文列值统计）。
  pub async fn find(
    &self,
    value: &str,
    path: &str,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .find(value, path)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  // -------------------------------------------------------------- 结构树

  /// 迁移 `get_db`。
  pub async fn get_db(&self, payload: &DialectPayload) -> Result<TreeNode> {
    let conn = self.connection(payload)?;
    conn.get_db().await.map_err(ServiceError::query)
  }

  /// 迁移 `show_schema`。
  pub async fn show_schema(&self, schema: &str, payload: &DialectPayload) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .show_schema(schema)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// 迁移 `show_column`。
  pub async fn show_column(
    &self,
    schema: Option<&str>,
    table: &str,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .show_column(schema, table)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// 迁移 `all_columns`。
  pub async fn all_columns(&self, payload: &DialectPayload) -> Result<Vec<Metadata>> {
    let conn = self.connection(payload)?;
    conn.all_columns().await.map_err(ServiceError::query)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn caches_one_connection_per_source() {
    let service = DbService::new();
    let payload = DialectPayload::duckdb(":memory:");
    let a = service.connection(&payload).unwrap();
    let b = service.connection(&payload).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(service.cached_count(), 1);

    service.evict(&payload);
    assert_eq!(service.cached_count(), 0);
  }

  #[test]
  fn unsupported_dialect_is_reported() {
    let service = DbService::new();
    let payload = DialectPayload {
      dialect: "postgres".into(),
      path: Some("x".into()),
      cwd: None,
    };
    assert!(matches!(
      service.connection(&payload),
      Err(ServiceError::UnsupportedDialect(_))
    ));
  }

  #[test]
  fn opened_files_dedupes_and_orders() {
    let files = OpenedFiles::default();
    files.push("/a.duckdb");
    files.push("/b.duckdb");
    files.push("/a.duckdb");
    assert_eq!(files.get(), vec!["/a.duckdb", "/b.duckdb"]);
    files.clear();
    assert!(files.get().is_empty());
  }
}