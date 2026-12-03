use std::collections::BTreeMap;
use std::path::Path;

use arrow::array::RecordBatch;
use arrow::datatypes::SchemaRef;
use arrow::ipc::writer::StreamWriter;
use arrow::json::ReaderBuilder;
use chrono::NaiveDate;
use serde::Serialize;

use crate::types::{Metadata, Table, TreeNode};

pub fn get_file_name<P: AsRef<Path>>(path: P) -> String {
  path
    .as_ref()
    .file_name()
    .unwrap_or_default()
    .to_string_lossy()
    .to_string()
}

/// Column child nodes of a file node (csv / parquet / xlsx).
///
/// Ids follow the `parent.child` rule used for database tables, so expanded state stays stable
/// across reloads (see `tree_data`'s module docs).
pub fn column_nodes(parent_path: &str, columns: Vec<(String, String)>) -> Vec<TreeNode> {
  columns
    .into_iter()
    .map(|(name, dtype)| TreeNode {
      path: format!("{parent_path}.{name}"),
      name,
      node_type: "column".to_string(),
      schema: None,
      size: None,
      comment: Some(dtype),
      children: None,
    })
    .collect()
}

pub fn build_tree(tables: Vec<Table>, columns: Vec<Metadata>) -> Vec<TreeNode> {
  let mut databases = vec![];

  // (db_name, table_name) -> Vec<(column_name, data_type)>
  let mut column_map: BTreeMap<(String, String), Vec<(String, String)>> = BTreeMap::new();
  for m in columns {
    column_map
      .entry((m.database.clone(), m.table.clone()))
      .or_default()
      .extend(m.columns);
  }

  // db_name -> schema_name -> Vec<TreeNode>
  let mut tree: BTreeMap<String, BTreeMap<String, Vec<TreeNode>>> = BTreeMap::new();

  for t in tables {
    let schemas = tree.entry(t.db_name.clone()).or_default();
    let schema_name = t.schema.clone().unwrap_or_else(|| "main".to_string());
    let nodes = schemas.entry(schema_name).or_default();

    let mut keys = vec![];
    if !t.db_name.is_empty() {
      keys.push(t.db_name.clone());
    }
    if let Some(ref schema) = t.schema {
      keys.push(schema.clone());
    }
    keys.push(t.table_name.clone());
    let path = keys.join(".");

    let cols = column_map
      .get(&(t.db_name.clone(), t.table_name.clone()))
      .map(|cols| {
        cols
          .iter()
          .map(|(name, dtype)| TreeNode {
            name: name.clone(),
            path: format!("{path}.{name}"),
            node_type: "column".to_string(),
            children: None,
            schema: None,
            size: None,
            comment: Some(dtype.clone()),
          })
          .collect::<Vec<_>>()
      })
      .unwrap_or_default();

    nodes.push(TreeNode {
      name: t.table_name,
      path,
      node_type: t.r#type,
      schema: t.schema,
      children: if cols.is_empty() { None } else { Some(cols) },
      size: t.size,
      comment: None,
    });
  }

  for (db_name, schemas) in &tree {
    let mut schema_children = vec![];

    for (schema_name, nodes) in schemas {
      let mut table_type_children = vec![];
      for node in nodes {
        table_type_children.push(node.clone());
      }

      schema_children.push(TreeNode {
        name: schema_name.to_string(),
        path: format!("{db_name}.{schema_name}"),
        node_type: "schema".to_string(),
        children: if table_type_children.is_empty() {
          None
        } else {
          Some(table_type_children)
        },
        size: None,
        schema: Some(schema_name.clone()),
        comment: None,
      });
    }

    databases.push(TreeNode {
      name: db_name.to_string(),
      path: db_name.to_string(),
      node_type: "database".to_string(),
      schema: None,
      children: Some(schema_children),
      size: None,
      comment: None,
    });
  }

  databases
}

pub fn date_to_days(t: &NaiveDate) -> i32 {
  t.signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
    .num_days() as i32
}

pub fn json_to_arrow<S: Serialize>(rows: &[S], schema: SchemaRef) -> anyhow::Result<RecordBatch> {
  let mut decoder = ReaderBuilder::new(schema).build_decoder()?;
  decoder.serialize(rows)?;
  let batch = decoder
    .flush()?
    .ok_or_else(|| anyhow::anyhow!("no batch from decoder"))?;
  Ok(batch)
}

pub fn serialize_preview(record: &RecordBatch) -> Result<Vec<u8>, arrow::error::ArrowError> {
  let mut writer = StreamWriter::try_new(Vec::new(), &record.schema())?;
  writer.write(record)?;
  writer.into_inner()
}

/// Check the delimiter of CSV
pub fn detect_separator(path: &str) -> anyhow::Result<u8> {
  use std::collections::HashMap;
  use std::fs::File;
  use std::io::{BufRead, BufReader};

  let file = File::open(path)?;
  let reader = BufReader::new(file);

  let mut lines_iter = reader.lines();

  let seg_symbols = [b';', b',', b'\t', b'|', b'^'];
  let mut separators_count: HashMap<u8, usize> = seg_symbols.iter().map(|&c| (c, 0)).collect();
  let mut max_count = 0;
  let mut separator = b',';

  // read next line after skipping
  if let Some(next_line) = lines_iter.next() {
    let line = next_line?;
    for c in line.as_bytes() {
      if let Some(count) = separators_count.get_mut(c) {
        *count += 1;
        if *count > max_count {
          max_count = *count;
          separator = *c;
        }
      }
    }
  }

  Ok(separator)
}
