//! 端到端验证：真实 DuckDB 文件 → 结构树 → 查询 → 分页（AC-1），
//! 以及导出三种格式（AC-4）与 CSV 分块导入（P2-5）。
//!
//! 这些测试落在 `app-service` 而不是 UI 层，是因为它们验证的是数据链路：
//! 同一批断言如果在 UI 测试里写，就只能覆盖「渲染没崩」，覆盖不到 SQL 语义。

use std::path::PathBuf;

use app_service::dialect::DialectPayload;
use app_service::{DbService, ExportFormat, LoadCsvOptions, OpenedFiles};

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
  let result =
    pollster::block_on(service.query_table("top_users", 10, 0, "", "id", &payload)).unwrap();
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

// ---------------------------------------------------------------- P2-4 导出
//
// 这三条用例验证的是「产物真的能读回来」，而不是「函数返回 Ok」：导出走的是
// DuckDB 的 `COPY`，一旦 `format` 拼错或分隔符没传进去，语句本身仍然成功，
// 只有重新读取产物才能发现。AC-4 要求的就是这个层面的对等。

/// 用 DuckDB 自己读回 CSV，返回 (列名, 行数)。
///
/// 分隔符显式传给 `read_csv_auto`：不传的话它以自动嗅探为准，我们的断言就
/// 会变成「嗅探器猜对了」，而不是「导出时真的用了这个分隔符」。
fn read_csv(path: &std::path::Path, delimiter: char) -> (Vec<String>, usize) {
  let conn = duckdb::Connection::open_in_memory().unwrap();
  let source = format!(
    "read_csv_auto('{}', delim='{delimiter}', header=true, all_varchar=false)",
    path.to_string_lossy().replace('\\', "/")
  );

  let total: i64 = conn
    .prepare(&format!("select count(*) from {source}"))
    .unwrap()
    .query_row([], |row| row.get(0))
    .unwrap();

  let names: Vec<String> = conn
    .prepare(&format!("describe select * from {source}"))
    .unwrap()
    .query_map([], |row| row.get(0))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap();

  (names, total as usize)
}

#[test]
fn export_csv_writes_all_rows_with_custom_separator() {
  let dir = tempfile::tempdir().unwrap();
  let (_db, payload) = sample_db(&dir);
  let out = dir.path().join("users.csv");

  let service = DbService::new();
  let summary = pollster::block_on(service.export(
    "select id, name from users order by id",
    out.to_string_lossy().as_ref(),
    Some("csv"),
    Some(";"),
    &payload,
  ))
  .unwrap();

  assert!(out.is_file(), "产物文件必须存在");
  assert_eq!(summary.format, ExportFormat::Csv);
  assert_eq!(summary.sql, "select id, name from users order by id");

  // 分隔符生效：用 `;` 读回三行；用默认 `,` 读不回三列。
  let (_, rows) = read_csv(&out, ';');
  assert_eq!(rows, 3);

  let text = std::fs::read_to_string(&out).unwrap();
  assert!(
    text.contains(';'),
    "自定义分隔符必须落到产物里，实际内容: {text}"
  );
  assert!(
    text.to_lowercase().contains("alice"),
    "数据行必须写进产物: {text}"
  );
}

#[test]
fn export_parquet_is_readable_and_keeps_total() {
  let dir = tempfile::tempdir().unwrap();
  let (_db, payload) = sample_db(&dir);
  let out = dir.path().join("users.parquet");

  let service = DbService::new();
  pollster::block_on(service.export(
    "select * from users",
    out.to_string_lossy().as_ref(),
    Some("parquet"),
    None,
    &payload,
  ))
  .unwrap();

  assert!(out.is_file());
  let size = std::fs::metadata(&out).unwrap().len();
  assert!(size > 0, "parquet 产物不能是空文件");

  // 读回：parquet 自带 schema，行数必须与源表一致。
  let conn = duckdb::Connection::open_in_memory().unwrap();
  let path = out.to_string_lossy().replace('\\', "/");
  let total: i64 = conn
    .prepare(&format!("select count(*) from read_parquet('{path}')"))
    .unwrap()
    .query_row([], |row| row.get(0))
    .unwrap();
  assert_eq!(total, 3);

  let columns: i64 = conn
    .prepare(&format!(
      "select count(*) from (describe select * from read_parquet('{path}'))"
    ))
    .unwrap()
    .query_row([], |row| row.get(0))
    .unwrap();
  assert_eq!(columns, 3);
}

#[test]
fn export_xlsx_produces_a_zip_container() {
  let dir = tempfile::tempdir().unwrap();
  let (_db, payload) = sample_db(&dir);
  let out = dir.path().join("users.xlsx");

  let service = DbService::new();
  pollster::block_on(service.export(
    "select * from users",
    out.to_string_lossy().as_ref(),
    Some("xlsx"),
    None,
    &payload,
  ))
  .unwrap();

  let bytes = std::fs::read(&out).unwrap();
  assert!(bytes.len() > 1024, "xlsx 产物体积异常: {}", bytes.len());
  // xlsx 是 OOXML：本质是 zip，必须以 `PK\x03\x04` 开头。
  assert_eq!(&bytes[..4], b"PK\x03\x04", "xlsx 必须是 zip 容器");
}

#[test]
fn export_infers_format_from_extension_and_strips_paging_wrapper() {
  let dir = tempfile::tempdir().unwrap();
  let (_db, payload) = sample_db(&dir);
  let out = dir.path().join("wrapped.csv");

  // 模拟表格视图的分页包装：导出必须还原成用户的原始语句。
  let wrapped = "select * from (select id, name from users) ____ limit 500 offset 0";
  let service = DbService::new();
  let summary = pollster::block_on(service.export(
    wrapped,
    out.to_string_lossy().as_ref(),
    None,
    None,
    &payload,
  ))
  .unwrap();

  assert_eq!(summary.format, ExportFormat::Csv);
  assert!(
    !summary.sql.contains("____"),
    "分页包装必须被剥离: {}",
    summary.sql
  );
  let (_, rows) = read_csv(&out, ',');
  assert_eq!(rows, 3, "剥离包装后仍应导出全部 3 行");
}

// ------------------------------------------------------------ P2-5 CSV 导入

/// 生成 `rows` 行的两列 CSV（无引号、无逗号，便于切块逻辑原样处理）。
fn write_csv_fixture(path: &std::path::Path, rows: usize) {
  let mut text = String::from("id,name\n");
  for i in 0..rows {
    text.push_str(&format!("{i},row{i}\n"));
  }
  std::fs::write(path, text).unwrap();
}

/// 读回导入产物：返回 (表名列表, `t1` 行数, 列类型)。
fn inspect_import(report: &app_service::CsvLoadReport) -> (Vec<String>, usize, Vec<String>) {
  let conn = duckdb::Connection::open(&report.duckdb_path).unwrap();
  let mut tables: Vec<String> = conn
    .prepare("select table_name from information_schema.tables where table_schema = 'main'")
    .unwrap()
    .query_map([], |row| row.get(0))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap();
  tables.sort();

  let total: i64 = conn
    .prepare(&format!("select count(*) from {}", report.table_name))
    .unwrap()
    .query_row([], |row| row.get(0))
    .unwrap();

  let types: Vec<String> = conn
    .prepare(&format!(
      "select data_type from information_schema.columns \
       where table_name = '{}' order by ordinal_position",
      report.table_name
    ))
    .unwrap()
    .query_map([], |row| row.get(0))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap();

  (tables, total as usize, types)
}

#[test]
fn load_csv_chunked_import_keeps_every_row() {
  let dir = tempfile::tempdir().unwrap();
  let csv = dir.path().join("chunked.csv");
  write_csv_fixture(&csv, 25);

  let service = DbService::new();
  let mut options = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  // 25 行按 10 行切块 → 3 块（10/10/5），边界行不能丢也不能重复。
  options.chunk_size = Some(10);

  let report = pollster::block_on(service.load_csv(options)).unwrap();
  assert_eq!(report.table_name, "t1");
  assert!(
    report.duckdb_path.ends_with("chunked.duckdb"),
    "目标库应替换扩展名: {}",
    report.duckdb_path
  );
  assert!(
    report.message.contains('3'),
    "回执应说明切了 3 块: {}",
    report.message
  );

  let (tables, rows, _) = inspect_import(&report);
  assert_eq!(tables, vec!["t1".to_string()]);
  assert_eq!(rows, 25, "分块导入后总行数必须与源 CSV 一致");
}

#[test]
fn load_csv_without_chunking_imports_in_one_pass() {
  let dir = tempfile::tempdir().unwrap();
  let csv = dir.path().join("direct.csv");
  write_csv_fixture(&csv, 7);

  let service = DbService::new();
  let mut options = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  options.chunk_size = None;
  options.table_name = "people".into();

  let report = pollster::block_on(service.load_csv(options)).unwrap();
  let (tables, rows, _) = inspect_import(&report);
  assert_eq!(tables, vec!["people".to_string()]);
  assert_eq!(rows, 7);
}

#[test]
fn load_csv_all_varchar_forces_text_types() {
  let dir = tempfile::tempdir().unwrap();
  let csv = dir.path().join("typed.csv");
  // 前几行全是整数，自动推断会给出 BIGINT；all_varchar 必须阻止这件事。
  std::fs::write(&csv, "id,score\n1,10\n2,20\n3,30\n").unwrap();

  let service = DbService::new();
  let mut options = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  options.all_varchar = true;
  options.chunk_size = Some(2);

  let report = pollster::block_on(service.load_csv(options)).unwrap();
  let (_, rows, types) = inspect_import(&report);
  assert_eq!(rows, 3);
  assert!(
    types.iter().all(|t| t.contains("VARCHAR")),
    "所有列都应是 VARCHAR，实际: {types:?}"
  );
}

#[test]
fn load_csv_rejects_bad_options_before_touching_disk() {
  let dir = tempfile::tempdir().unwrap();
  let service = DbService::new();

  // 路径不存在：必须报错，而不是让 `csv2duckdb` 在后台线程 panic。
  let missing = LoadCsvOptions::new(dir.path().join("nope.csv").to_string_lossy().to_string());
  assert!(pollster::block_on(service.load_csv(missing)).is_err());

  // 表名为空。
  let csv = dir.path().join("ok.csv");
  write_csv_fixture(&csv, 1);
  let mut options = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  options.table_name = "  ".into();
  assert!(pollster::block_on(service.load_csv(options.clone())).is_err());

  // 引号必须是单字符。
  let mut options = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  options.quote = "\"\"".into();
  assert!(pollster::block_on(service.load_csv(options)).is_err());
}
