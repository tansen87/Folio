//! Data-source descriptor and connection construction (port of `cmd.rs::get_dialect`).

use std::sync::Arc;

use datasource::dialect::Connection;
use datasource::dialect::duckdb::DuckDbConnection;
use datasource::dialect::file::FileConnection;
use datasource::dialect::folder::FolderConnection;
use serde::{Deserialize, Serialize};

use crate::error::{Result, ServiceError};

/// Identifies a data source
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DialectPayload {
  pub dialect: String,
  pub path: Option<String>,
  pub cwd: Option<String>,
}

impl DialectPayload {
  pub fn duckdb(path: impl Into<String>) -> Self {
    Self {
      dialect: "duckdb".into(),
      path: Some(path.into()),
      cwd: None,
    }
  }

  pub fn folder(path: impl Into<String>) -> Self {
    Self {
      dialect: "folder".into(),
      path: Some(path.into()),
      cwd: None,
    }
  }

  pub fn file(path: impl Into<String>) -> Self {
    Self {
      dialect: "file".into(),
      path: Some(path.into()),
      cwd: None,
    }
  }

  pub fn with_cwd(mut self, cwd: impl Into<String>) -> Self {
    self.cwd = Some(cwd.into());
    self
  }

  /// Cache key: one connection object per (dialect, path, cwd) triple.
  pub fn key(&self) -> String {
    format!(
      "{}|{}|{}",
      self.dialect,
      self.path.as_deref().unwrap_or(""),
      self.cwd.as_deref().unwrap_or("")
    )
  }
}

/// Build a connection from a payload. The old version returned `Option`; "unsupported" is now an explicit error.
pub fn build_connection(payload: &DialectPayload) -> Result<Arc<dyn Connection>> {
  let conn: Arc<dyn Connection> = match payload.dialect.as_str() {
    "folder" => Arc::new(FolderConnection {
      path: require_path(payload)?,
      cwd: payload.cwd.clone(),
    }),
    "file" => Arc::new(FileConnection {
      path: require_path(payload)?,
    }),
    "duckdb" => Arc::new(DuckDbConnection::new(
      payload
        .path
        .clone()
        .unwrap_or_else(|| ":memory:".to_string()),
      payload.cwd.clone(),
    )),
    other => return Err(ServiceError::UnsupportedDialect(other.to_string())),
  };
  Ok(conn)
}

fn require_path(payload: &DialectPayload) -> Result<String> {
  payload.path.clone().ok_or_else(|| {
    ServiceError::UnsupportedDialect(format!("{} data source has no path", payload.dialect))
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rejects_unknown_dialect() {
    let payload = DialectPayload {
      dialect: "mysql".into(),
      path: Some("/tmp/x".into()),
      cwd: None,
    };
    match build_connection(&payload) {
      Err(ServiceError::UnsupportedDialect(name)) => assert_eq!(name, "mysql"),
      other => panic!("expected UnsupportedDialect, got {:?}", other.is_ok()),
    }
  }

  #[test]
  fn folder_requires_path() {
    let payload = DialectPayload {
      dialect: "folder".into(),
      path: None,
      cwd: None,
    };
    assert!(build_connection(&payload).is_err());
  }

  #[test]
  fn duckdb_defaults_to_memory() {
    let payload = DialectPayload {
      dialect: "duckdb".into(),
      path: None,
      cwd: None,
    };
    assert!(build_connection(&payload).is_ok());
  }

  #[test]
  fn cache_key_distinguishes_sources() {
    assert_ne!(
      DialectPayload::duckdb("a.duckdb").key(),
      DialectPayload::duckdb("b.duckdb").key()
    );
    assert_eq!(
      DialectPayload::folder("/data").key(),
      DialectPayload::folder("/data").key()
    );
  }
}
