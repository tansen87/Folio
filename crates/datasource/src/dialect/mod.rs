use anyhow::Result;
use async_trait::async_trait;
use itertools::Itertools;

use crate::dialect::sql::first_stmt;
use crate::types::{Metadata, RawArrowData, TreeNode};
use crate::writer::batch_write;

pub mod duckdb;
pub mod file;
pub mod folder;
pub mod sql;

#[async_trait]
pub trait Connection: Sync + Send {
  async fn get_db(&self) -> Result<TreeNode>;

  async fn query(&self, _sql: &str, _limit: usize, _offset: usize) -> Result<RawArrowData> {
    unimplemented!()
  }

  async fn query_count(&self, _sql: &str) -> Result<usize> {
    unimplemented!()
  }

  async fn query_all(&self, _sql: &str) -> Result<RawArrowData> {
    unimplemented!()
  }

  fn dialect(&self) -> &'static str {
    "generic"
  }

  /// Run `sql` for one result page.
  ///
  /// `order_by` is the body of an `order by` (already quoted, no keyword) and sorts the **result
  /// set**: it is put on the paging wrapper, never inside the statement, so a grid header sort
  /// also works when the user's own SQL already orders, aggregates or has a `limit` of its own.
  ///
  /// `limit: None` means "no paging": the statement runs as written and `total` is whatever came
  /// back - there is no page to offset into, so no separate count query is issued.
  async fn paging_query(
    &self,
    sql: &str,
    limit: Option<usize>,
    offset: Option<usize>,
    order_by: &str,
  ) -> Result<RawArrowData> {
    let mut sql = sql.to_string();
    let dialect = self.dialect();
    let stmt = first_stmt(dialect, &sql);

    if let Some(ref _stmt) = stmt {
      sql = sql::limit_stmt(dialect, _stmt, limit, offset, order_by).unwrap_or(sql);
    }
    let mut res = self.query(&sql, 0, 0).await?;

    // Only a paged query needs a total; without a limit the page *is* the whole result.
    if limit.is_some()
      && let Some(ref _stmt) = stmt
      && let Some(count_sql) = sql::count_stmt(dialect, _stmt)
    {
      log::info!("count_sql: {count_sql}");
      if let Ok(count) = self.query_count(&count_sql).await {
        res.total = count;
      };
    }
    Ok(res)
  }

  async fn _sql_row_count(&self, _sql: &str) -> Result<usize> {
    unimplemented!()
  }

  async fn query_table(
    &self,
    table: &str,
    limit: usize,
    offset: usize,
    where_: &str,
    order_by: &str,
  ) -> Result<RawArrowData> {
    let mut sql = self._table_query_sql(table, where_, order_by);

    if limit != 0 {
      sql = format!("{sql} limit {limit}");
    }
    if offset != 0 {
      sql = format!("{sql} offset {offset}");
    }

    let res = self.query(&sql, 0, 0).await;

    let total = self
      .table_row_count(table, where_)
      .await
      .unwrap_or_default();

    res.map(|r| RawArrowData { total, ..r })
  }

  async fn show_schema(&self, _schema: &str) -> Result<RawArrowData> {
    unimplemented!()
  }

  async fn show_column(&self, _schema: Option<&str>, _table: &str) -> Result<RawArrowData> {
    unimplemented!()
  }

  async fn all_columns(&self) -> Result<Vec<Metadata>> {
    Ok(vec![])
  }

  async fn drop_table(&self, _schema: Option<&str>, _table: &str) -> Result<String> {
    unimplemented!()
  }

  async fn table_row_count(&self, _table: &str, _where: &str) -> Result<usize> {
    unimplemented!()
  }

  fn _table_count_sql(&self, table: &str, where_: &str) -> String {
    let mut sql = format!("select count(*) as num from {table}");
    if !where_.trim().is_empty() {
      sql = format!("{sql} where {where_}");
    }
    sql
  }

  fn normalize(&self, name: &str) -> String {
    if name.contains(' ') {
      format!("`{name}`")
    } else {
      name.to_string()
    }
  }

  fn _table_query_sql(&self, table: &str, where_: &str, order_by: &str) -> String {
    let table = table.split(".").map(|item| self.quote(item)).join(".");
    let mut sql = format!("select * from {table}");
    if !where_.trim().is_empty() {
      sql = format!("{sql} where {where_}");
    }
    if !order_by.trim().is_empty() {
      sql = format!("{sql} order by {order_by}");
    }
    sql
  }

  async fn export(
    &self,
    sql: &str,
    file: &str,
    format: &str,
    separator: Option<&str>,
  ) -> Result<()> {
    let batch = self.query(sql, 0, 0).await?.batch;
    batch_write(file, &batch, format, separator)?;
    Ok(())
  }

  async fn find(&self, _value: &str, _path: &str) -> Result<RawArrowData> {
    unimplemented!()
  }

  async fn execute(&self, _sql: &str) -> Result<usize> {
    unimplemented!()
  }

  fn validator(&self, _id: &str) -> bool {
    true
  }

  fn start_quote(&self) -> &'static str {
    "`"
  }

  fn end_quote(&self) -> &'static str {
    "`"
  }

  fn quote(&self, identifier: &str) -> String {
    let start_quote = self.start_quote();
    let end_quote = self.end_quote();
    if identifier.starts_with(start_quote) && identifier.ends_with(end_quote) {
      return identifier.to_string();
    }

    if self.validator(identifier) {
      return identifier.to_string();
    }

    let escaped = identifier.replace(end_quote, &format!("{}{}", end_quote, end_quote));
    format!("{}{}{}", start_quote, escaped, end_quote)
  }
}
