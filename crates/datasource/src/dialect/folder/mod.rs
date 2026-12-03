use std::fs;
use std::path::Path;

use anyhow::Result;
use arrow::array::{Array, StringArray};
use async_trait::async_trait;
use glob::glob;
use walkdir::WalkDir;

use crate::dialect::Connection;
use crate::dialect::duckdb::duckdb_sync;
use crate::types::{Metadata, RawArrowData, TreeNode};
use crate::utils::{column_nodes, detect_separator};

#[derive(Debug, Default)]
pub struct FolderConnection {
  pub path: String,
  pub cwd: Option<String>,
}

#[async_trait]
impl Connection for FolderConnection {
  async fn get_db(&self) -> Result<TreeNode> {
    let mut root = directory_tree(&self.path).ok_or_else(|| anyhow::anyhow!("null"))?;
    // Describe every file once, on open: the tree is loaded in a background task, so the window
    // stays responsive; a file that cannot be described simply keeps no field rows.
    if let Ok(conn) = self.connect() {
      attach_file_columns(&conn, &mut root);
    }
    Ok(root)
  }

  async fn query(&self, sql: &str, _limit: usize, _offset: usize) -> Result<RawArrowData> {
    let conn = self.connect()?;
    duckdb_sync::query(&conn, sql)
  }

  #[allow(clippy::unused_async)]
  async fn query_count(&self, sql: &str) -> Result<usize> {
    let conn = self.connect()?;
    let total = conn.query_row(sql, [], |row| row.get::<_, usize>(0))?;
    Ok(total)
  }

  async fn all_columns(&self) -> Result<Vec<Metadata>> {
    self._all_columns()
  }

  async fn show_column(&self, _schema: Option<&str>, table: &str) -> Result<RawArrowData> {
    let path = Path::new(table);

    let ext = path.extension().unwrap_or_default();
    let sql = if path.is_dir() {
      let mut tmp = vec![];
      let pattern = format!("{table}/**/*.parquet");
      if exist_glob(&pattern) {
        tmp.push(format!("SELECT '*.parquet' as file_type, * FROM (DESCRIBE select * FROM read_parquet('{pattern}', union_by_name = true))"));
      }

      let pattern = format!("{table}/**/*.csv");
      if exist_glob(&pattern) {
        tmp.push(format!("SELECT '*.csv' as file_type, * FROM (DESCRIBE select * FROM read_csv_auto('{pattern}', union_by_name = true))"));
      }

      tmp.join("\n union all \n")
    } else if ext == "parquet" {
      format!("DESCRIBE select * from read_parquet('{table}')")
    } else if ext == "csv" {
      let sep = detect_separator(table).map_err(|e| anyhow::anyhow!("{e}"))?;
      let sep_str = String::from(sep as char);
      format!("DESCRIBE select * from read_csv('{table}', union_by_name=true, sep='{sep_str}')")
    } else {
      String::new()
    };
    log::info!("show columns: {}", &sql);
    self.query(&sql, 0, 0).await
  }

  async fn drop_table(&self, _schema: Option<&str>, table: &str) -> Result<String> {
    let path = Path::new(table);
    if path.is_dir() {
      fs::remove_dir_all(path)?;
    } else {
      fs::remove_file(path)?;
    }
    Ok(String::new())
  }

  async fn table_row_count(&self, table: &str, r#where: &str) -> Result<usize> {
    let conn = self.connect()?;
    let sql = self._table_count_sql(table, r#where);
    let total = conn.query_row(&sql, [], |row| row.get::<_, u32>(0))?;
    let total = total.to_string().parse()?;
    Ok(total)
  }

  fn normalize(&self, name: &str) -> String {
    name.to_string()
  }

  async fn export(
    &self,
    sql: &str,
    file: &str,
    format: &str,
    separator: Option<&str>,
  ) -> Result<()> {
    let conn = self.connect()?;

    let _ = duckdb_sync::export(&conn, sql, file, format, separator)?;

    Ok(())
  }

  #[allow(clippy::unused_async)]
  async fn find(&self, value: &str, table: &str) -> Result<RawArrowData> {
    let path = Path::new(table);

    let ext = path.extension().unwrap_or_default();
    let sql = if path.is_dir() {
      let mut tmp = vec![];
      let pattern = format!("{table}/**/*.parquet");
      if exist_glob(&pattern) {
        tmp.push(format!(
          "select * FROM read_parquet('{pattern}', union_by_name=true, filename=true)"
        ));
      }

      let pattern = format!("{table}/**/*.csv");
      if exist_glob(&pattern) {
        tmp.push(format!(
          "select * FROM read_csv_auto('{pattern}', union_by_name=true, filename=true)"
        ));
      }

      tmp.join("\n union all \n")
    } else if ext == "parquet" {
      format!("select * from read_parquet('{table}', union_by_name=true, filename=true)")
    } else if ext == "csv" {
      let sep = detect_separator(table).map_err(|e| anyhow::anyhow!("{e}"))?;
      let sep_str = String::from(sep as char);
      format!(
        "select * from read_csv('{table}', union_by_name=true, filename=true, sep='{sep_str}')"
      )
    } else if ext == "xlsx" {
      format!("select * from read_xlsx('{table}', ignore_errors=true)")
    } else {
      String::new()
    };

    if sql.is_empty() {
      return Err(anyhow::anyhow!("file does not exist"));
    }
    log::info!("show columns: {}", &sql);

    let describe = format!("SELECT * FROM (DESCRIBE {sql})");
    let res = self.query(&describe, 0, 0).await;

    let mut likes = vec![];
    if let Ok(r) = res
      && let Some(col) = r.batch.column_by_name("column_name")
      && let Some(arr) = col.as_any().downcast_ref::<StringArray>()
    {
      for c in arr.into_iter().flatten() {
        let like = format!(
          "select filename, '{c}' as col from ({sql}) where CAST(\"{c}\" AS VARCHAR) like '%{value}%'"
        );
        likes.push(like);
      }
    }
    let detail = likes.join("\n union all \n");
    let sql = format!("select filename, col, count(*) as count from ({detail}) group by all");
    log::info!("{}", sql);
    self.query(&sql, 0, 0).await
  }
}

impl FolderConnection {
  fn connect(&self) -> Result<duckdb::Connection> {
    let conn = duckdb::Connection::open_in_memory()?;
    conn.execute(&format!("SET file_search_path='{}'", self.path.clone()), [])?;
    Ok(conn)
  }

  fn _all_columns(&self) -> Result<Vec<Metadata>> {
    let extensions = ["csv", "parquet", "xlsx"];
    let files: Vec<_> = WalkDir::new(self.path.clone())
      .into_iter()
      .filter_map(|e| e.ok())
      .filter(|entry| {
        let path = entry.path();
        path.is_file()
          && path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| extensions.contains(&ext.to_lowercase().as_str()))
            .unwrap_or(false)
      })
      .collect();

    let mut data = vec![];
    for file in files {
      let path = file
        .path()
        .strip_prefix(&self.path)?
        .display()
        .to_string()
        .replace('\\', "/");
      data.push(Metadata {
        database: String::new(),
        table: format!("./{}", path),
        columns: vec![],
      });
    }
    Ok(data)
  }
}

/// Attach column children to every csv / parquet / xlsx node of a directory tree.
///
/// Field rows hang under the file they belong to, so expanding a file answers "what is in here"
/// the same way expanding a database table does.
fn attach_file_columns(conn: &duckdb::Connection, node: &mut TreeNode) {
  if let Some(children) = node.children.as_mut() {
    for child in children {
      attach_file_columns(conn, child);
    }
    return;
  }

  if !matches!(node.node_type.as_str(), "csv" | "parquet" | "xlsx") {
    return;
  }

  if let Some(columns) = duckdb_sync::describe_file_columns(conn, &node.path, &node.node_type) {
    node.children = Some(column_nodes(&node.path, columns));
  }
}

pub fn directory_tree<P: AsRef<Path>>(path: P) -> Option<TreeNode> {
  let path = path.as_ref();
  let is_dir = path.is_dir();
  let name = path
    .file_name()
    .unwrap_or_default()
    .to_string_lossy()
    .to_string();

  let support_types = ["csv", "parquet", "xlsx"];

  let mut node_type = String::from("path");
  let mut size = None;

  if !is_dir {
    size = path.metadata().ok().map(|m| m.len());

    if let Some(file_ext) = path.extension() {
      let file_ext = file_ext.to_string_lossy().to_string();
      if !support_types.contains(&file_ext.as_str()) {
        return None;
      }

      if name.starts_with("~$") && name.ends_with(".xlsx") {
        return None;
      }

      if name.starts_with("~$") && file_ext == "xlsx" {
        return None;
      }

      node_type = file_ext;
    }
  };

  let mut children = None;

  if is_dir && let Ok(entries) = fs::read_dir(path) {
    let mut child_nodes = Vec::new();
    for entry in entries.flatten() {
      let child_path = entry.path();
      if let Some(child_node) = directory_tree(&child_path) {
        child_nodes.push(child_node);
      }
    }

    child_nodes.sort_by(|a, b| {
      (a.node_type == "path")
        .cmp(&(b.node_type == "path"))
        .reverse()
        .then(a.name.cmp(&b.name))
    });

    children = Some(child_nodes);
  }

  Some(TreeNode {
    name,
    path: path.display().to_string().replace('\\', "/"),
    schema: None,
    children,
    node_type,
    size,
    comment: None,
  })
}

fn exist_glob(pattern: &str) -> bool {
  if let Ok(ref mut items) = glob(pattern)
    && let Some(Ok(_)) = items.next()
  {
    return true;
  }
  false
}
