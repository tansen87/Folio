//! 导出格式与参数校验（P2-4）。
//!
//! 迁移前这段逻辑散在 `ExportFileDialog.tsx` 与 `cmd.rs::export` 两处：
//! 前端只负责把 `format` 字符串传下来，后端再用 `file.split('.').next_back()`
//! 猜格式。猜错时（例如 `a.csv.tmp`）会静默写成别的格式，所以这里把
//! 「格式」建模成枚举，解析失败直接报错。
//!
//! 分隔符也有同样的隐患：`writer::write_csv` 取 `separator.as_bytes()[0]`，
//! 空串会 panic。旧前端把 `\t` 转成真正的制表符后传下来，但用户手输的空串
//! 没有校验。这里统一在 service 层收敛。

use std::path::Path;

use crate::error::{Result, ServiceError};

/// 支持的导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
  Csv,
  Parquet,
  Xlsx,
}

impl ExportFormat {
  /// 解析导出格式。`format` 为空时按文件扩展名推断。
  ///
  /// 旧实现在这里用了 `split('.').next_back()`：对 `a.b.csv` 得到 `csv`
  /// 没问题，但对没有扩展名的路径会返回整条路径，随后 `batch_write` 什么
  /// 都不写却返回成功。这里改为显式失败。
  pub fn resolve(format: Option<&str>, file: &str) -> Result<Self> {
    let raw = match format.map(str::trim).filter(|f| !f.is_empty()) {
      Some(raw) => raw.to_string(),
      None => Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_lowercase())
        .ok_or_else(|| {
          ServiceError::Export(format!("无法从文件名推断导出格式，且未指定 format: {file}"))
        })?,
    };

    match raw.to_lowercase().as_str() {
      "csv" => Ok(Self::Csv),
      "parquet" => Ok(Self::Parquet),
      "xlsx" => Ok(Self::Xlsx),
      other => Err(ServiceError::Export(format!("不支持的导出格式: {other}"))),
    }
  }

  pub fn as_str(self) -> &'static str {
    match self {
      Self::Csv => "csv",
      Self::Parquet => "parquet",
      Self::Xlsx => "xlsx",
    }
  }

  pub fn extension(self) -> &'static str {
    self.as_str()
  }
}

/// 分隔符候选。与旧版 `ExportFileDialog` 的下拉项一一对应。
pub const SEPARATORS: [(&str, &str); 5] = [
  (",", "逗号 ,"),
  ("|", "竖线 |"),
  (";", "分号 ;"),
  ("^", "脱字符 ^"),
  ("\t", "制表符 \\t"),
];

/// 规范化分隔符：空串 → `None`（由 `writer` 用默认值），多字符 → 错误。
///
/// `writer::write_csv` 只取第一个字节，所以「逗号+空格」这类输入会被静默
/// 截成逗号。与其让用户猜，不如明确拒绝。
pub fn normalize_separator(separator: Option<&str>) -> Result<Option<String>> {
  let Some(separator) = separator else {
    return Ok(None);
  };
  // 界面上「制表符」一项可能被写成字面量 `\t` 两个字符。
  let separator = if separator == "\\t" { "\t" } else { separator };
  let separator = separator.trim_matches(|c| c == ' ');

  if separator.is_empty() {
    return Ok(None);
  }

  let mut chars = separator.chars();
  let first = chars.next().expect("checked non-empty");
  if chars.next().is_some() {
    return Err(ServiceError::Export(format!(
      "分隔符必须是单个字符：{separator:?}"
    )));
  }

  Ok(Some(first.to_string()))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn resolves_explicit_format() {
    assert_eq!(
      ExportFormat::resolve(Some("CSV"), "out.bin").unwrap(),
      ExportFormat::Csv
    );
    assert_eq!(
      ExportFormat::resolve(Some("parquet"), "out").unwrap(),
      ExportFormat::Parquet
    );
    assert_eq!(
      ExportFormat::resolve(Some("xlsx"), "out").unwrap(),
      ExportFormat::Xlsx
    );
  }

  #[test]
  fn infers_from_extension() {
    assert_eq!(
      ExportFormat::resolve(None, "/tmp/a.b.csv").unwrap(),
      ExportFormat::Csv
    );
    assert_eq!(
      ExportFormat::resolve(None, "C:/tmp/out.PARQUET").unwrap(),
      ExportFormat::Parquet
    );
  }

  #[test]
  fn rejects_unknown_and_missing_format() {
    assert!(ExportFormat::resolve(Some("json"), "a.json").is_err());
    // 旧实现会在这里静默成功。
    assert!(ExportFormat::resolve(None, "/tmp/no_extension").is_err());
  }

  #[test]
  fn separator_is_single_char_or_default() {
    assert_eq!(normalize_separator(None).unwrap(), None);
    assert_eq!(normalize_separator(Some("  ")).unwrap(), None);
    assert_eq!(
      normalize_separator(Some(",")).unwrap().as_deref(),
      Some(",")
    );
    assert_eq!(
      normalize_separator(Some("\\t")).unwrap().as_deref(),
      Some("\t")
    );
    assert!(normalize_separator(Some(",,")).is_err());
    assert!(normalize_separator(Some("; ")).is_ok());
  }
}
