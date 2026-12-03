use std::path::PathBuf;

use anyhow::Result;
use async_trait::async_trait;

use crate::dialect::Connection;
use crate::dialect::duckdb::duckdb_sync;
use crate::types::{RawArrowData, TreeNode};
use crate::utils::{column_nodes, get_file_name};

#[derive(Debug, Default)]
pub struct FileConnection {
  pub path: String,
}

impl FileConnection {
  fn connect(&self) -> Result<duckdb::Connection> {
    Ok(duckdb::Connection::open_in_memory()?)
  }
}

#[async_trait]
impl Connection for FileConnection {
  async fn get_db(&self) -> Result<TreeNode> {
    let path = PathBuf::from(self.path.as_str());
    let ext = path
      .extension()
      .unwrap_or_default()
      .to_string_lossy()
      .to_string();

    let mut node = TreeNode {
      path: self.path.clone(),
      name: get_file_name(&self.path),
      node_type: ext.clone(),
      schema: None,
      children: None,
      size: None,
      comment: None,
    };

    // A single-file source itself is the table, so its fields hang directly under the root row.
    // Failure to describe (unsupported / malformed file) only loses the fields, not the source.
    if let Ok(conn) = self.connect()
      && let Some(columns) = duckdb_sync::describe_file_columns(&conn, &self.path, &ext)
    {
      node.children = Some(column_nodes(&node.path, columns));
    }

    Ok(node)
  }

  async fn query(&self, sql: &str, _limit: usize, _offset: usize) -> Result<RawArrowData> {
    let conn = self.connect()?;
    duckdb_sync::query(&conn, sql)
  }

  /// Total row count for paging (`paging_query` wraps the statement in `select count(*)`).
  ///
  /// Without this the trait default is `unimplemented!()`, which panics on the background
  /// executor: running `select * from 'a.csv'` in a query tab killed the process.
  #[allow(clippy::unused_async)]
  async fn query_count(&self, sql: &str) -> Result<usize> {
    let conn = self.connect()?;
    let total = conn.query_row(sql, [], |row| row.get::<_, usize>(0))?;
    Ok(total)
  }

  async fn table_row_count(&self, table: &str, r#where: &str) -> Result<usize> {
    let conn = self.connect()?;
    let sql = self._table_count_sql(table, r#where);
    let total = conn.query_row(&sql, [], |row| row.get::<_, usize>(0))?;
    Ok(total)
  }

  fn normalize(&self, name: &str) -> String {
    name.to_string()
  }
}
