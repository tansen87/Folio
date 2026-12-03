use std::collections::HashMap;

use anyhow::Result;
use arrow::array::{Array, RecordBatch, StringArray};

use crate::types::{Metadata, RawArrowData, Table, Title, TreeNode};
use crate::utils::{build_tree, get_file_name};

#[derive(Debug)]
pub struct DuckDbSyncConnection {
  pub(crate) inner: duckdb::Connection,
  pub path: String,
  pub cwd: Option<String>,
}

impl DuckDbSyncConnection {
  pub(crate) fn new(path: Option<String>, cwd: Option<String>) -> duckdb::Result<Self> {
    let cfg = duckdb::Config::default();
    let path = path.unwrap_or(":memory:".to_string());
    let inner = duckdb::Connection::open_with_flags(&path, cfg)?;
    if let Some(_cwd) = cwd.clone() {
      inner.execute(
        format!("SET file_search_path='{_cwd}'").as_str(),
        duckdb::params![],
      )?;
    }
    Ok(Self { path, inner, cwd })
  }

  pub(crate) fn show_schema(&self, schema: &str) -> Result<RecordBatch> {
    let sql = format!(
      "select * from information_schema.tables where table_schema='{schema}' order by table_type, table_name"
    );
    self.query_arrow(&sql)
  }

  pub fn all_columns(&self) -> Result<Vec<Metadata>> {
    let sql = "
    select table_catalog, table_schema, table_name, column_name, data_type
    from information_schema.columns
    group by all
    ";
    let mut stmt = self.inner.prepare(sql)?;

    let rows = stmt.query_map([], |row| {
      Ok((
        row.get::<_, String>(0)?, // database
        row.get::<_, String>(2)?, // table_name
        row.get::<_, String>(3)?, // column_name
        row.get::<_, String>(4)?, // column_type
      ))
    })?;

    let mut table_map: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
    for row in rows {
      let (db, table, column, r#type) = row?;
      table_map
        .entry((db.clone(), table.clone()))
        .or_default()
        .push((column, r#type));
    }

    let metadata = table_map
      .into_iter()
      .map(|((database, table), columns)| Metadata {
        database,
        table,
        columns,
      })
      .collect();
    Ok(metadata)
  }

  pub fn drop_table(&self, table: &str) -> Result<()> {
    let sql = format!("DROP VIEW IF EXISTS {table}");
    log::warn!("drop: {}", &sql);
    self.inner.execute(&sql, [])?;
    let sql = format!("DROP TABLE IF EXISTS {table}");
    log::warn!("drop: {}", &sql);
    self.inner.execute(&sql, [])?;
    Ok(())
  }

  pub fn get_tables(&self) -> Result<Vec<Table>> {
    let sql = r"
    select table_catalog, table_schema, table_name, table_type, if(table_type='VIEW', 'view', 'table') as type
    from information_schema.tables order by table_type, table_name";

    let mut stmt = self.inner.prepare(sql)?;

    let tables = stmt
      .query_map([], |row| {
        Ok(Table {
          db_name: row.get(0)?,
          schema: row.get(1)?,
          table_name: row.get(2)?,
          table_type: row.get(3)?,
          r#type: row.get(4)?,
          size: None,
        })
      })?
      .flatten()
      .collect::<Vec<_>>();
    Ok(tables)
  }

  pub fn get_db(&self) -> Result<TreeNode> {
    let tables = self.get_tables()?;
    let columns = self.all_columns()?;
    Ok(TreeNode {
      name: get_file_name(&self.path),
      path: self.path.clone(),
      node_type: "root".to_string(),
      schema: None,
      children: Some(build_tree(tables, columns)),
      size: None,
      comment: None,
    })
  }

  pub fn query(&self, sql: &str) -> Result<(Vec<Title>, RecordBatch)> {
    let mut stmt = self.inner.prepare(sql)?;
    let frames = stmt.query_arrow(duckdb::params![])?;
    let schema = frames.get_schema();
    let records: Vec<_> = frames.collect();

    let titles: Vec<_> = stmt
      .column_names()
      .iter()
      .enumerate()
      .map(|(i, name)| Title {
        name: name.clone(),
        r#type: stmt.column_type(i).to_string(),
      })
      .collect();

    let batch = arrow::compute::concat_batches(&schema, &records)?;
    Ok((titles, batch))
  }

  pub fn query_arrow(&self, sql: &str) -> Result<RecordBatch> {
    let mut stmt = self.inner.prepare(sql)?;
    let frames = stmt.query_arrow(duckdb::params![])?;
    let schema = frames.get_schema();
    let records: Vec<_> = frames.collect();
    let batch = arrow::compute::concat_batches(&schema, &records)?;
    Ok(batch)
  }

  pub fn export(&self, sql: &str, file: &str, format: &str, separator: Option<&str>) -> Result<()> {
    export(&self.inner, sql, file, format, separator)
  }
}

pub fn query(conn: &duckdb::Connection, sql: &str) -> Result<RawArrowData> {
  let mut stmt = conn.prepare(sql)?;
  let frames = stmt.query_arrow([])?;
  let schema = frames.get_schema();
  let records: Vec<_> = frames.collect();

  let titles: Vec<_> = stmt
    .column_names()
    .iter()
    .enumerate()
    .map(|(i, name)| Title {
      name: name.clone(),
      r#type: stmt.column_type(i).to_string(),
    })
    .collect();

  let batch = arrow::compute::concat_batches(&schema, &records)?;
  let total = batch.num_rows();

  Ok(RawArrowData {
    total,
    batch,
    titles: Some(titles),
    sql: Some(sql.to_string()),
  })
}

/// Describe a local data file (csv / parquet / xlsx) as `(column name, column type)` pairs.
///
/// The table functions mirror [`crate::dialect::folder`] and the grid's `table_expression`, so the
/// types shown in the tree match the types in the data view. Any failure (malformed CSV, missing
/// `excel` extension) returns `None`: the tree shows the file without fields instead of failing
/// the whole data source.
pub fn describe_file_columns(
  conn: &duckdb::Connection,
  path: &str,
  ext: &str,
) -> Option<Vec<(String, String)>> {
  let path = path.replace('\\', "/");
  let source = match ext.to_ascii_lowercase().as_str() {
    "csv" => format!("read_csv_auto('{path}', union_by_name=true)"),
    "parquet" => format!("read_parquet('{path}', union_by_name=true)"),
    "xlsx" => format!("read_xlsx('{path}', all_varchar=true)"),
    _ => return None,
  };

  let sql = format!("select column_name, column_type from (describe select * from {source})");
  let batch = query(conn, &sql).ok()?.batch;
  let names = batch.column(0).as_any().downcast_ref::<StringArray>()?;
  let types = batch.column(1).as_any().downcast_ref::<StringArray>()?;

  Some(
    (0..names.len())
      .map(|i| (names.value(i).to_string(), types.value(i).to_string()))
      .collect(),
  )
}

pub fn export(
  conn: &duckdb::Connection,
  sql: &str,
  file: &str,
  format: &str,
  separator: Option<&str>,
) -> Result<()> {
  let sql = if format == "xlsx" {
    format!("INSTALL excel; LOAD excel; COPY ({sql}) TO '{file}' (FORMAT xlsx, HEADER true)")
  } else if format == "csv" {
    let sep = separator.unwrap_or("|");
    format!("COPY ({sql}) TO '{file}' (DELIMITER '{sep}', FORMAT {format})")
  } else {
    format!("COPY ({sql}) TO '{file}' (FORMAT {format})")
  };

  Ok(conn.execute_batch(&sql)?)
}
