use std::sync::Mutex;
use std::time::Instant;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sqlformat::{FormatOptions, QueryParams};
use tauri::State;

use crate::api::ArrowResponse;
use connector::dialect::Connection;
use connector::dialect::duckdb::{DuckDbConnection, csv::csv2duckdb_with_options};
use connector::dialect::file::FileConnection;
use connector::dialect::folder::FolderConnection;
use connector::types::{Metadata, TreeNode};

pub struct OpenedFiles(pub Mutex<Option<Vec<String>>>);

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DialectPayload {
  pub dialect: String,
  pub path: Option<String>,
  pub cwd: Option<String>,
}

async fn get_dialect(
  DialectPayload { dialect, path, cwd }: DialectPayload,
) -> Option<Box<dyn Connection>> {
  match dialect.as_str() {
    "folder" => Some(Box::new(FolderConnection { path: path?, cwd })),
    "file" => Some(Box::new(FileConnection { path: path? })),
    "duckdb" => Some(Box::new(DuckDbConnection {
      path: path.unwrap_or(":memory:".to_string()),
      cwd,
    })),
    _ => None,
  }
}

fn dialect_err(dialect: &str) -> String {
  format!("not support dialect: {dialect}")
}

#[tauri::command]
pub async fn query(
  sql: String,
  limit: usize,
  offset: usize,
  dialect: DialectPayload,
) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  let start = Instant::now();
  let res = d.query(&sql, limit, offset).await;
  Ok(ArrowResponse::from_raw_data(
    res,
    Some(start.elapsed().as_millis()),
  ))
}

#[tauri::command]
pub async fn paging_query(
  sql: String,
  limit: usize,
  offset: usize,
  dialect: DialectPayload,
) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  let start = Instant::now();
  let res = d.paging_query(&sql, Some(limit), Some(offset)).await;
  Ok(ArrowResponse::from_raw_data(
    res,
    Some(start.elapsed().as_millis()),
  ))
}

#[tauri::command]
pub async fn query_table(
  table: &str,
  limit: usize,
  offset: usize,
  #[allow(non_snake_case)] orderBy: Option<String>,
  r#where: Option<String>,
  dialect: DialectPayload,
) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  let start = Instant::now();
  let res = d
    .query_table(
      table,
      limit,
      offset,
      &r#where.unwrap_or_default(),
      &orderBy.unwrap_or_default(),
    )
    .await;
  Ok(ArrowResponse::from_raw_data(
    res,
    Some(start.elapsed().as_millis()),
  ))
}

#[tauri::command]
pub async fn table_row_count(
  table: &str,
  condition: &str,
  dialect: DialectPayload,
) -> Result<usize, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  d.table_row_count(table, condition)
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn export(
  sql: String,
  file: String,
  format: Option<String>,
  separator: Option<String>,
  dialect: DialectPayload,
) -> Result<(), String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  let format = format.unwrap_or_else(|| file.split('.').next_back().unwrap_or("csv").to_string());

  // strip wrapper: select * from (...) ____ limit 500 offset 0
  let re = Regex::new(r"select \* from \((.*?)\) ____ limit 500 offset 0")
    .map_err(|e| format!("{e}"))?;
  let clean_sql = re.replace(&sql, |caps: &regex::Captures| caps[1].to_string());

  d.export(&clean_sql, &file, &format, separator.as_deref())
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn opened_files(state: State<'_, OpenedFiles>) -> Result<Vec<String>, String> {
  Ok(
    state
      .0
      .lock()
      .map_err(|e| format!("{e}"))?
      .as_ref()
      .cloned()
      .unwrap_or_default(),
  )
}

#[tauri::command]
pub async fn get_db(dialect: DialectPayload) -> Result<TreeNode, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  d.get_db().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn show_schema(schema: &str, dialect: DialectPayload) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  Ok(ArrowResponse::from_raw_data(
    d.show_schema(schema).await,
    None,
  ))
}

#[tauri::command]
pub async fn show_column(
  schema: Option<&str>,
  table: &str,
  dialect: DialectPayload,
) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  Ok(ArrowResponse::from_raw_data(
    d.show_column(schema, table).await,
    None,
  ))
}

#[tauri::command]
pub async fn drop_table(
  schema: Option<&str>,
  table: &str,
  dialect: DialectPayload,
) -> Result<String, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  d.drop_table(schema, table).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn format_sql(sql: &str) -> Result<String, String> {
  Ok(sqlformat::format(
    sql,
    &QueryParams::default(),
    &FormatOptions::default(),
  ))
}

#[tauri::command]
pub async fn find(
  value: &str,
  path: &str,
  dialect: DialectPayload,
) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  Ok(ArrowResponse::from_raw_data(
    d.find(value, path).await,
    None,
  ))
}

#[tauri::command]
pub async fn all_columns(dialect: DialectPayload) -> Result<Vec<Metadata>, String> {
  let d = get_dialect(dialect.clone())
    .await
    .ok_or_else(|| dialect_err(&dialect.dialect))?;
  d.all_columns().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn load_csv(
  path: String,
  quote: String,
  table_name: String,
  all_varchar: String,
  chunk_size: Option<usize>,
) -> Result<String, String> {
  let start = Instant::now();
  csv2duckdb_with_options(path, quote, table_name, all_varchar, chunk_size)
    .await
    .map(|_| format!("{:.2}", start.elapsed().as_secs_f64()))
    .map_err(|e| format!("{e}"))
}
