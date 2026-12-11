//! Data-access service: the read half of the 14 `cmd.rs` commands (P1-1).
//!
//! Three things changed with the port:
//!
//! 1. **No longer Tauri commands.** Arguments and returns are plain Rust values, no IPC
//!    codec; the `RecordBatch` goes straight to the UI.
//! 2. **`ArrowResponse` is gone.** It existed to ship Arrow bytes over IPC; [`QueryResult`]
//!    now carries the `RecordBatch` itself.
//! 3. **Connections are cached** (§8.1). The old code called `connect()` per command, which
//!    meant an empty db every time for `:memory:` and repeated handle opens for files.
//!
//! Note: `datasource::Connection`'s `async fn`s wrap **synchronous** DuckDB calls
//! (§8.1.1). Every `async fn` here must therefore run on a background thread
//! (`background_executor().spawn(...)` at the call site) - **never `.await` on the GPUI
//! main thread**.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use arrow::record_batch::RecordBatch;
use datasource::dialect::Connection;
use datasource::dialect::duckdb::csv::csv2duckdb_with_options;
use datasource::types::{Metadata, RawArrowData, Title, TreeNode};

use crate::dialect::{DialectPayload, build_connection};
use crate::error::{InputError, Result, ServiceError};
use crate::export::{ExportFormat, normalize_separator};
use crate::sql_format::SqlFormatter;

/// Result of one query. Replaces the Tauri-side `ArrowResponse`.
#[derive(Debug, Clone)]
pub struct QueryResult {
  pub batch: RecordBatch,
  /// Total rows (the matching count when paging, not `batch.num_rows()`).
  pub total: usize,
  /// The SQL that actually ran; shown in the toolbar and used by P2 export.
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

  /// Empty result: schema present, zero rows. Lets the UI render "succeeded, no data".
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

/// "Recently opened files", replacing the Tauri-side `State<OpenedFiles>`.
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

/// Data-access service.
///
/// Connections are cached by [`DialectPayload::key`]. What is cached is the **connection
/// object**, not a database handle: `DuckDbConnection::connect()` opens a fresh handle each
/// time and P1 leaves `datasource/` as it was. Caching keeps path and `cwd` resolution
/// stable and saves rebuilding the config on every scroll.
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

  /// Get (or build) a connection. No IO here, only map lookups and inserts.
  ///
  /// The map lock is held across the lookup and the build: building is a pure struct
  /// construction, and two callers racing between "miss" and "insert" would otherwise get two
  /// different connection objects for one source — each with its own operation lock, so two
  /// DuckDB handles could still be opened on the same file at once.
  pub fn connection(&self, payload: &DialectPayload) -> Result<Arc<dyn Connection>> {
    let key = payload.key();
    let mut cache = self
      .connections
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner());

    if let Some(conn) = cache.get(&key) {
      return Ok(conn.clone());
    }

    let conn = build_connection(payload)?;
    cache.insert(key, conn.clone());
    Ok(conn)
  }

  /// Drop the cached connection of a source (called after closing a file).
  pub fn evict(&self, payload: &DialectPayload) {
    if let Ok(mut cache) = self.connections.lock() {
      cache.remove(&payload.key());
    }
  }

  pub fn cached_count(&self) -> usize {
    self.connections.lock().map(|m| m.len()).unwrap_or(0)
  }

  // ---------------------------------------------------------------- queries

  /// Port of `query`.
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

  /// Port of `paging_query`: push `limit/offset` into the SQL and fetch the total too.
  ///
  /// `order_by` is the body of an `order by` (quoted, keyword excluded) applied to the **result
  /// set**, which is how a grid header sort reaches statement results - see
  /// [`Connection::paging_query`]. `limit: None` means "no paging": run the statement as written
  /// and report the fetched row count as the total (the old "limit off" switch).
  pub async fn paging_query(
    &self,
    sql: String,
    limit: Option<usize>,
    offset: Option<usize>,
    order_by: &str,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .paging_query(&sql, limit, offset, order_by)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// Port of `query_table`. Empty `order_by` / `where_sql` mean no ordering / filtering.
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

  /// Port of `table_row_count`.
  pub async fn table_row_count(
    &self,
    table: &str,
    condition: &str,
    payload: &DialectPayload,
  ) -> Result<usize> {
    let conn = self.connection(payload)?;
    conn
      .table_row_count(table, condition)
      .await
      .map_err(ServiceError::query)
  }

  /// Port of `find` (full-text value counts over a folder / file).
  pub async fn find(
    &self,
    value: &str,
    path: &str,
    payload: &DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn.find(value, path).await.map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  // ------------------------------------------------------------- schema tree

  /// Port of `get_db`.
  pub async fn get_db(&self, payload: &DialectPayload) -> Result<TreeNode> {
    let conn = self.connection(payload)?;
    conn.get_db().await.map_err(ServiceError::query)
  }

  /// Port of `show_schema`.
  pub async fn show_schema(&self, schema: &str, payload: &DialectPayload) -> Result<QueryResult> {
    let conn = self.connection(payload)?;
    let started = Instant::now();
    let raw = conn
      .show_schema(schema)
      .await
      .map_err(ServiceError::query)?;
    Ok(QueryResult::from_raw(raw, started.elapsed().as_millis()))
  }

  /// Port of `show_column`.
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

  /// Port of `all_columns`.
  pub async fn all_columns(&self, payload: &DialectPayload) -> Result<Vec<Metadata>> {
    let conn = self.connection(payload)?;
    conn.all_columns().await.map_err(ServiceError::query)
  }

  /// Port of `drop_table`. Returns DuckDB's receipt (currently an empty string).
  pub async fn drop_table(
    &self,
    schema: Option<&str>,
    table: &str,
    payload: &DialectPayload,
  ) -> Result<String> {
    let conn = self.connection(payload)?;
    conn
      .drop_table(schema, table)
      .await
      .map_err(ServiceError::query)
  }

  // ------------------------------------------------------------ write / export

  /// Port of `export` (P2-4).
  ///
  /// Two differences from the old implementation:
  ///
  /// 1. Paging-wrapper removal is delegated to [`crate::sql_format::SqlFormatter::strip_paging_wrapper`],
  ///    which carries `(?s)` and therefore also handles multi-line SQL. The old regex lacked
  ///    it and silently exported the outer `select` instead of the user's statement.
  /// 2. Format and separator are validated first, so `file.split('.')` cannot pick the wrong
  ///    format and an empty separator cannot panic `writer` on `as_bytes()[0]`.
  pub async fn export(
    &self,
    sql: &str,
    file: &str,
    format: Option<&str>,
    separator: Option<&str>,
    payload: &DialectPayload,
  ) -> Result<ExportSummary> {
    let format = ExportFormat::resolve(format, file)?;
    let separator = normalize_separator(separator)?;
    let conn = self.connection(payload)?;

    let clean = SqlFormatter::strip_paging_wrapper(sql).into_owned();
    let started = Instant::now();
    conn
      .export(&clean, file, format.as_str(), separator.as_deref())
      .await
      .map_err(|err| ServiceError::Export(err.to_string()))?;

    Ok(ExportSummary {
      path: file.to_string(),
      format,
      elapsed_ms: started.elapsed().as_millis(),
      sql: clean,
    })
  }

  /// Port of `load_csv` (P2-5).
  ///
  /// The target db is the same as before: a `.duckdb` next to the csv with the same stem.
  /// `chunk_size` of `None` / 0 uses DuckDB's one-shot `read_csv`, otherwise rows are
  /// imported in chunks.
  ///
  /// The old version returned a pre-formatted duration string; this returns structured
  /// data and leaves presentation to the UI.
  pub async fn load_csv(&self, options: LoadCsvOptions) -> Result<CsvLoadReport> {
    let path = options.normalized_path()?;
    let started = Instant::now();

    let message = csv2duckdb_with_options(
      path.to_string_lossy().to_string(),
      options.quote.clone(),
      options.table_name.clone(),
      options.all_varchar.to_string(),
      options.chunk_size(),
    )
    .await
    .map_err(|err| ServiceError::Csv(err.to_string()))?;

    Ok(CsvLoadReport {
      csv_path: path.to_string_lossy().to_string(),
      duckdb_path: options.duckdb_path(&path).to_string_lossy().to_string(),
      table_name: options.table_name,
      message,
      elapsed_ms: started.elapsed().as_millis(),
    })
  }
}

/// Export result. `path` is the file written, `sql` the statement after unwrapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
  pub path: String,
  pub format: ExportFormat,
  pub sql: String,
  pub elapsed_ms: u128,
}

/// CSV import options (the five fields of the old `LoadCsvDialog`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadCsvOptions {
  pub path: String,
  /// Quote character; the old default is `"`.
  pub quote: String,
  pub table_name: String,
  /// Read every column as VARCHAR, so the first rows cannot mislead type inference.
  pub all_varchar: bool,
  /// Rows per chunk; `None` / `Some(0)` means no chunking.
  pub chunk_size: Option<usize>,
}

impl LoadCsvOptions {
  /// Old defaults: `quote = '"'`, `table = "t1"`, `all_varchar = true`,
  /// `chunk = 10_000_000` rows.
  pub fn new(path: impl Into<String>) -> Self {
    Self {
      path: path.into(),
      quote: "\"".into(),
      table_name: "t1".into(),
      all_varchar: true,
      chunk_size: Some(10_000_000),
    }
  }

  /// Validate and normalise the path.
  ///
  /// An empty path or a missing file must be caught here: `csv2duckdb` calls
  /// `Path::parent().unwrap()`, so an empty path panics on the background thread, and a
  /// panic there just loses the task - the UI spins forever.
  pub fn normalized_path(&self) -> Result<std::path::PathBuf> {
    let trimmed = self.path.trim();
    if trimmed.is_empty() {
      return Err(ServiceError::invalid(InputError::PathEmpty));
    }
    let path = std::path::PathBuf::from(trimmed);
    if !path.is_file() {
      return Err(ServiceError::invalid(InputError::FileMissing));
    }
    if self.table_name.trim().is_empty() {
      return Err(ServiceError::invalid(InputError::EmptyTable));
    }
    if self.quote.chars().count() != 1 {
      return Err(ServiceError::invalid(InputError::QuoteLen));
    }
    Ok(path)
  }

  /// Target `.duckdb` path: same as before, extension swapped.
  pub fn duckdb_path(&self, csv: &std::path::Path) -> std::path::PathBuf {
    csv.with_extension("duckdb")
  }

  /// Chunk size passed to `csv2duckdb_with_options`. Zero means "no chunking".
  pub fn chunk_size(&self) -> Option<usize> {
    self.chunk_size.filter(|size| *size > 0)
  }
}

/// CSV import result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvLoadReport {
  pub csv_path: String,
  pub duckdb_path: String,
  pub table_name: String,
  /// Raw receipt from datasource ("single chunk / N chunks", etc.).
  pub message: String,
  pub elapsed_ms: u128,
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
