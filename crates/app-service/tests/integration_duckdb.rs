//! 端到端验证：真实 DuckDB 文件 → 结构树 → 查询 → 分页（对应 AC-1）。
//!
//! 这些测试落在 `app-service` 而不是 UI 层，是因为它们验证的是数据链路：
//! 同一批断言如果在 UI 测试里写，就只能覆盖「渲染没崩」，覆盖不到 SQL 语义。

use std::path::PathBuf;

use app_service::dialect::DialectPayload;
use app_service::{DbService, OpenedFiles};

fn sample_db(dir: &tempfile::TempDir) -> (PathBuf, DialectPayload) {
  let path = dir.path().join("sample.duckdb");

  {
    let conn = duckdb::Connection::open(&path).unwrap();
    conn
      .execute_batch(
        r#"
        create table users (id integer, name varchar, score double);
        insert into users values (1, 'alice', 91.5), (2, 'bob', 78.25), (3, 'carol', null);
        create view top_users as select * from users where score > 80;
        "#,
      )
      .unwrap();
  }

  let payload = DialectPayload::duckdb(path.to_string_lossy().to_string());
  (path, payload)
}

#[test]
fn opens_db_and_reads_full_tree() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let node = pollster::block_on(service.get_db(&payload)).unwrap();

  assert_eq!(node.node_type, "root");
  let children = node.children.expect("root must have children");
  assert!(!children.is_empty());

  // 树自顶向下：database → schema → table → column
  let database = &children[0];
  let schema = &database.children.as_ref().unwrap()[0];
  assert_eq!(schema.node_type, "schema");

  let tables = schema.children.as_ref().unwrap();
  let users = tables
    .iter()
    .find(|t| t.name == "users")
    .expect("users table must appear in the tree");
  assert_eq!(users.node_type, "table");

  let columns = users.children.as_ref().unwrap();
  let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
  assert!(names.contains(&"id"));
  assert!(names.contains(&"name"));
  assert!(names.contains(&"score"));
}

#[test]
fn query_table_returns_rows_and_total() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let result = pollster::block_on(service.query_table("users", 10, 0, "", "id", &payload)).unwrap();

  assert_eq!(result.total, 3);
  assert_eq!(result.batch.num_rows(), 3);
  assert_eq!(result.batch.num_columns(), 3);
  assert!(result.sql.as_deref().unwrap_or_default().contains("users"));
}

#[test]
fn paging_windows_the_rows_and_keeps_total() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let page1 = pollster::block_on(service.query_table("users", 2, 0, "", "id", &payload)).unwrap();
  let page2 = pollster::block_on(service.query_table("users", 2, 2, "", "id", &payload)).unwrap();

  assert_eq!(page1.total, 3);
  assert_eq!(page1.batch.num_rows(), 2);
  assert_eq!(page2.total, 3);
  assert_eq!(page2.batch.num_rows(), 1);
}

#[test]
fn where_and_order_by_are_applied() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let result = pollster::block_on(service.query_table(
    "users",
    10,
    0,
    "score is not null",
    "score desc",
    &payload,
  ))
  .unwrap();

  assert_eq!(result.total, 2, "null score must be filtered out");

  let names = result.batch.column(1);
  let names = names
    .as_any()
    .downcast_ref::<arrow::array::StringArray>()
    .unwrap();
  // score desc → alice(91.5) 在前
  assert_eq!(names.value(0), "alice");
  assert_eq!(names.value(1), "bob");
}

#[test]
fn view_is_queryable_like_a_table() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let result = pollster::block_on(service.query_table("top_users", 10, 0, "", "id", &payload)).unwrap();
  assert_eq!(result.total, 1);
}

#[test]
fn raw_sql_query_and_paging_wrapper_roundtrip() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let sql = "select count(*) as n from users".to_string();
  let result = pollster::block_on(service.query(sql.clone(), 0, 0, &payload)).unwrap();
  assert_eq!(result.batch.num_rows(), 1);
  assert_eq!(result.sql.as_deref(), Some(sql.as_str()));
}

#[test]
fn show_column_uses_information_schema() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let result = pollster::block_on(service.show_column(Some("main"), "users", &payload)).unwrap();
  assert_eq!(result.batch.num_rows(), 3, "users 有三列");
}

#[test]
fn all_columns_maps_tables_to_their_columns() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let metadata = pollster::block_on(service.all_columns(&payload)).unwrap();
  let users = metadata
    .iter()
    .find(|m| m.table == "users")
    .expect("users metadata");
  assert!(users.columns.iter().any(|(name, _)| name == "score"));
}

#[test]
fn connection_is_reused_across_calls() {
  let dir = tempfile::tempdir().unwrap();
  let (_path, payload) = sample_db(&dir);

  let service = DbService::new();
  let _ = pollster::block_on(service.get_db(&payload)).unwrap();
  let _ = pollster::block_on(service.query_table("users", 10, 0, "", "", &payload)).unwrap();

  assert_eq!(service.cached_count(), 1, "同一数据源只应缓存一条连接");
}

#[test]
fn opening_folder_lists_supported_files() {
  let dir = tempfile::tempdir().unwrap();
  std::fs::write(dir.path().join("a.csv"), "x,y\n1,2\n").unwrap();
  std::fs::write(dir.path().join("b.parquet"), b"not really parquet").unwrap();
  std::fs::write(dir.path().join("ignore.txt"), b"nope").unwrap();

  let payload = DialectPayload::folder(dir.path().to_string_lossy().to_string());
  let service = DbService::new();
  let node = pollster::block_on(service.get_db(&payload)).unwrap();

  let mut names = Vec::new();
  fn walk(node: &connector::types::TreeNode, names: &mut Vec<String>) {
    names.push(node.name.clone());
    for child in node.children.iter().flatten() {
      walk(child, names);
    }
  }
  for child in node.children.iter().flatten() {
    walk(child, &mut names);
  }

  assert!(names.iter().any(|n| n == "a.csv"));
  assert!(names.iter().any(|n| n == "b.parquet"));
  assert!(!names.iter().any(|n| n == "ignore.txt"), "txt 不受支持");
}

#[test]
fn opened_files_tracks_recent_sources() {
  let files = OpenedFiles::default();
  files.push("/tmp/a.duckdb");
  files.push("/tmp/b.parquet");
  assert_eq!(files.get(), vec!["/tmp/b.parquet", "/tmp/a.duckdb"]);
}