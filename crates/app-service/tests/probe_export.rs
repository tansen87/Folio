//! 导出与导入的**参数校验**（P2-4 / P2-5）。
//!
//! 成功路径在 `integration_duckdb.rs` 里（会写真实产物并读回）；这里专门
//! 覆盖「不该开始执行」的输入，因为这类错误一旦漏掉就会变成更难查的故障：
//!
//! | 输入 | 旧实现的行为 | 现在 |
//! | --- | --- | --- |
//! | 导出路径无扩展名 | `split('.').next_back()` 得到整条路径 → 静默不写 | 报错 |
//! | 分隔符为空串 | `as_bytes()[0]` panic | 回落默认值 |
//! | 分隔符多字节 | 只取第一个字节 → 静默截断 | 报错 |
//! | CSV 路径不存在 | `parent().unwrap()` 在后台线程 panic | 同步报错 |
//!
//! 文件名的来历：P2 期间它是手工核对产物格式的临时探针，之后直接留下来
//! 作为失败路径回归测试；`Cargo.toml` 没有为它单独声明 `[[test]]`，所以
//! 生成的可执行文件名沿用该路径。

use app_service::dialect::DialectPayload;
use app_service::{DbService, LoadCsvOptions};

fn seeded(dir: &tempfile::TempDir) -> DialectPayload {
  let path = dir.path().join("s.duckdb");
  duckdb::Connection::open(&path)
    .unwrap()
    .execute_batch("create table t (i integer); insert into t values (1), (2);")
    .unwrap();
  DialectPayload::duckdb(path.to_string_lossy().to_string())
}

#[test]
fn export_without_format_or_extension_is_rejected_before_writing() {
  let dir = tempfile::tempdir().unwrap();
  let payload = seeded(&dir);
  let out = dir.path().join("no_extension");

  let service = DbService::new();
  let err = pollster::block_on(service.export(
    "select * from t",
    &out.to_string_lossy(),
    None,
    None,
    &payload,
  ))
  .expect_err("无扩展名且未指定格式必须失败");

  assert!(
    err.to_string().contains("无法从文件名推断"),
    "实际错误: {err}"
  );
  assert!(!out.exists(), "校验失败时不能留下半个产物文件");
}

#[test]
fn export_with_unknown_format_is_rejected() {
  let dir = tempfile::tempdir().unwrap();
  let payload = seeded(&dir);
  let out = dir.path().join("out.json");

  let service = DbService::new();
  let err = pollster::block_on(service.export(
    "select * from t",
    &out.to_string_lossy(),
    Some("json"),
    None,
    &payload,
  ))
  .expect_err("不支持的格式必须失败");
  assert!(
    err.to_string().contains("不支持的导出格式"),
    "实际错误: {err}"
  );
  assert!(!out.exists());
}

#[test]
fn export_rejects_multi_character_separator() {
  let dir = tempfile::tempdir().unwrap();
  let payload = seeded(&dir);
  let out = dir.path().join("out.csv");

  let service = DbService::new();
  let err = pollster::block_on(service.export(
    "select * from t",
    &out.to_string_lossy(),
    Some("csv"),
    Some(",, "),
    &payload,
  ))
  .expect_err("多字符分隔符必须失败");
  assert!(err.to_string().contains("单个字符"), "实际错误: {err}");
  assert!(!out.exists());
}

#[test]
fn export_empty_separator_falls_back_instead_of_panicking() {
  let dir = tempfile::tempdir().unwrap();
  let payload = seeded(&dir);
  let out = dir.path().join("blank_sep.csv");

  let service = DbService::new();
  // 旧实现在 `writer::write_csv` 里对空串取 `as_bytes()[0]` 直接 panic。
  let summary = pollster::block_on(service.export(
    "select * from t",
    &out.to_string_lossy(),
    Some("csv"),
    Some("   "),
    &payload,
  ))
  .expect("空分隔符应回落默认值而不是崩溃");

  assert_eq!(summary.format.as_str(), "csv");
  assert!(out.is_file());
}

#[test]
fn load_csv_validates_path_and_options_before_spawning() {
  let dir = tempfile::tempdir().unwrap();
  let service = DbService::new();

  let missing = LoadCsvOptions::new(dir.path().join("absent.csv").to_string_lossy().to_string());
  let err = pollster::block_on(service.load_csv(missing)).expect_err("缺文件必须失败");
  assert!(err.to_string().contains("不存在"), "实际错误: {err}");

  let empty = LoadCsvOptions::new("");
  assert!(pollster::block_on(service.load_csv(empty)).is_err());

  let csv = dir.path().join("ok.csv");
  std::fs::write(&csv, "a\n1\n").unwrap();

  let mut blank_table = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  blank_table.table_name = "   ".into();
  assert!(pollster::block_on(service.load_csv(blank_table)).is_err());

  let mut two_quotes = LoadCsvOptions::new(csv.to_string_lossy().to_string());
  two_quotes.quote = "''".into();
  assert!(pollster::block_on(service.load_csv(two_quotes)).is_err());
}
