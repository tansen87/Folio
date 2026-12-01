//! 统一错误类型（§8.2）。
//!
//! 迁移前错误是一个 `String`：IPC 边界上只能传字符串。迁移后 UI 需要按
//! 「不支持的数据源 / 查询失败 / 导出失败」渲染不同提示，所以用
//! `thiserror` 枚举表达，UI 侧 `match` 分支即可，无需解析文案。

use std::path::Path;

/// service 层统一错误。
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
  /// `connector` 用的是 `anyhow`，跨层时统一收敛到 `Query`。
  ///
  /// 单独拆一个函数而不是 `From`，是为了让「哪个调用点算查询失败」显式可见，
  /// 避免导出失败被悄悄归到查询分类里。
  pub fn query(err: impl std::fmt::Display) -> Self {
    Self::Query(err.to_string())
  }

  /// 把错误包装成带文件路径的 IO 错误，便于用户定位。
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
