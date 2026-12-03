//! Single error type (§8.2).
//!
//! Before the port, errors were `String`s: all an IPC boundary can carry. The UI now
//! renders different hints per kind (unsupported source / query failed / export failed),
//! so this is a `thiserror` enum the UI can `match` instead of parsing messages.

use std::path::Path;

/// The error type shared by the whole service layer.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
  #[error("不支持的数据源类型: {0}")]
  UnsupportedDialect(String),

  #[error("查询失败: {0}")]
  Query(String),

  #[error("导出失败: {0}")]
  Export(String),

  #[error("CSV 导入失败: {0}")]
  Csv(String),

  #[error("文件读写失败: {0}")]
  Io(#[from] std::io::Error),

  #[error("序列化失败: {0}")]
  Serde(#[from] serde_json::Error),

  #[error("未打开任何数据源")]
  NoActiveSource,

  #[error("{0}")]
  Other(String),
}

pub type Result<T> = std::result::Result<T, ServiceError>;

impl ServiceError {
  /// `datasource` speaks `anyhow`; every cross-layer failure lands here as `Query`.
  ///
  /// A dedicated function instead of `From` keeps "which call site counts as a query
  /// failure" explicit, so export errors are not silently filed under queries.
  pub fn query(err: impl std::fmt::Display) -> Self {
    Self::Query(err.to_string())
  }

  /// Wrap an error into an IO error carrying the path, so users can locate the file.
  pub fn io_at(path: &Path, err: std::io::Error) -> Self {
    Self::Io(std::io::Error::new(
      err.kind(),
      format!("{}: {err}", path.display()),
    ))
  }
}

impl From<anyhow::Error> for ServiceError {
  fn from(err: anyhow::Error) -> Self {
    Self::Other(err.to_string())
  }
}
