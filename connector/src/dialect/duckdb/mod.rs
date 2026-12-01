use anyhow::Result;
use async_trait::async_trait;
use regex::Regex;

use crate::dialect::Connection;
use crate::dialect::duckdb::duckdb_sync::DuckDbSyncConnection;
use crate::types::{Metadata, RawArrowData, TreeNode};

pub mod csv;
pub mod duckdb_sync;

#[derive(Debug, Default)]
pub struct DuckDbConnection {
  pub path: String,
  pub cwd: Option<String>,
}

#[async_trait]
impl Connection for DuckDbConnection {
  async fn get_db(&self) -> Result<TreeNode> {
    Ok(self.connect()?.get_db()?)
  }

  async fn query(&self, sql: &str, _limit: usize, _offset: usize) -> Result<RawArrowData> {
    let (titles, batch) = self.connect()?.query(sql)?;
    let total = batch.num_rows();
    Ok(RawArrowData {
      total,
      batch,
      titles: Some(titles),
      sql: Some(sql.to_string()),
    })
  }

  #[allow(clippy::unused_async)]
  async fn query_count(&self, sql: &str) -> Result<usize> {
    let total = self
      .connect()?
      .inner
      .query_row(sql, [], |row| row.get::<_, usize>(0))?;
    Ok(total)
  }

  fn dialect(&self) -> &'static str {
    "duckdb"
  }

  async fn show_schema(&self, schema: &str) -> Result<RawArrowData> {
    let batch = self.connect()?.show_schema(schema)?;
    Ok(RawArrowData::from_batch(batch))
  }

  async fn show_column(&self, schema: Option<&str>, table: &str) -> Result<RawArrowData> {
    let (db, tbl) = if let Some(s) = schema {
      (s, table)
    } else {
      let parts: Vec<&str> = table.split('.').collect();
      match parts.len() {
        1 => ("main", parts[0]),
        2 => (parts[0], parts[1]),
        _ => (parts[parts.len() - 2], parts[parts.len() - 1]),
      }
    };
    let sql = format!(
      "select * from information_schema.columns where table_schema='{db}' and table_name='{tbl}'"
    );
    log::info!("show columns: {}", &sql);
    self.query(&sql, 0, 0).await
  }

  async fn all_columns(&self) -> Result<Vec<Metadata>> {
    Ok(self.connect()?.all_columns()?)
  }

  async fn drop_table(&self, schema: Option<&str>, table: &str) -> Result<String> {
    let (db, tbl) = if let Some(s) = schema {
      (s, table)
    } else {
      let parts: Vec<&str> = table.split('.').collect();
      match parts.len() {
        1 => ("", parts[0]),
        2 => (parts[0], parts[1]),
        _ => (parts[0], parts[parts.len() - 1]),
      }
    };

    let table_name = if db.is_empty() {
      tbl.to_string()
    } else {
      format!("{db}.{tbl}")
    };
    self.connect()?.drop_table(&table_name)?;
    Ok(String::new())
  }

  async fn table_row_count(&self, table: &str, r#where: &str) -> Result<usize> {
    let conn = self.connect()?;
    let sql = self._table_count_sql(table, r#where);
    let total = conn
      .inner
      .query_row(&sql, [], |row| row.get::<_, usize>(0))?;
    Ok(total)
  }

  fn normalize(&self, name: &str) -> String {
    if name.contains(' ') {
      format!("\"{name}\"")
    } else {
      name.to_string()
    }
  }

  async fn export(
    &self,
    sql: &str,
    file: &str,
    format: &str,
    separator: Option<&str>,
  ) -> Result<()> {
    self.connect()?.export(sql, file, format, separator)?;
    Ok(())
  }
  fn start_quote(&self) -> &'static str {
    "\""
  }
  fn end_quote(&self) -> &'static str {
    "\""
  }
  fn validator(&self, id: &str) -> bool {
    if id.is_empty() {
      return false;
    }

    if id.starts_with("'") && id.ends_with("'") {
      return true;
    }

    if let Ok(res) = Regex::new(r"^[a-zA-Z_][a-zA-Z0-9_]*\([^)]*\)$")
      && res.is_match(id)
    {
      return true;
    }

    let mut chars = id.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_alphabetic() || first == '_') {
      return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
  }
}

impl DuckDbConnection {
  pub(crate) fn connect(&self) -> Result<DuckDbSyncConnection> {
    Ok(DuckDbSyncConnection::new(
      Some(self.path.clone()),
      self.cwd.clone(),
    )?)
  }
}
