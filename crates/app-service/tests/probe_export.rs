//! **Argument validation** for export and import (P2-4 / P2-5).
//!
//! The success paths live in `integration_duckdb.rs` (they write real artefacts and read
//! them back). This file covers inputs that must never start executing, because such a miss
//! turns into a much harder bug:
//!
//! | Input | Old behaviour | Now |
//! | --- | --- | --- |
//! | Export path without extension | `split('.').next_back()` returns the whole path -> silently writes nothing | error |
//! | Empty separator | `as_bytes()[0]` panics | falls back to the default |
//! | Multi-byte separator | first byte only -> silent truncation | error |
//! | Missing CSV path | `parent().unwrap()` panics on a background thread | synchronous error |
//!
//! On the name: during P2 this was a throwaway probe for inspecting artefact formats, kept
//! afterwards as a failure-path regression test. `Cargo.toml` declares no `[[test]]` for it,
//! so the binary keeps this file name.

use app_service::dialect::DialectPayload;
use app_service::{DbService, InputError, LoadCsvOptions, ServiceError};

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
    err.to_string().contains("cannot infer the export format"),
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
    err.to_string().contains("unsupported export format"),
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
  assert!(err.to_string().contains("one character"), "实际错误: {err}");
  assert!(!out.exists());
}

#[test]
fn export_empty_separator_falls_back_instead_of_panicking() {
  let dir = tempfile::tempdir().unwrap();
  let payload = seeded(&dir);
  let out = dir.path().join("blank_sep.csv");

  let service = DbService::new();
  // The old code indexed `as_bytes()[0]` on an empty string inside `writer::write_csv` and panicked.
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
  // A typed cause, not a message: the UI phrases it from `InputError::FileMissing`.
  assert!(
    matches!(err, ServiceError::InvalidInput(InputError::FileMissing)),
    "实际错误: {err}"
  );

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
