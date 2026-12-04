//! Export formats and argument validation (P2-4).
//!
//! Before the port this lived in two places: `ExportFileDialog.tsx` passed a `format`
//! string down and `cmd.rs::export` guessed from `file.split('.').next_back()`.
//! A bad guess (e.g. `a.csv.tmp`) silently wrote another format, so the format is an
//! enum now and an unknown value is an error.
//!
//! Separators had the same problem: `writer::write_csv` takes `separator.as_bytes()[0]`,
//! which panics on an empty string. The old frontend turned `\t` into a real tab, but an
//! empty manual input was never checked. Validation now lives in the service layer.

use std::path::Path;

use crate::error::{Result, ServiceError};

/// Supported export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
  Csv,
  Parquet,
  Xlsx,
}

impl ExportFormat {
  /// Resolve a format; an empty `format` falls back to the file extension.
  ///
  /// The old version used `split('.').next_back()`: fine for `a.b.csv`, but a path
  /// without an extension returned the whole path and `batch_write` then wrote nothing
  /// while reporting success. It fails explicitly now.
  pub fn resolve(format: Option<&str>, file: &str) -> Result<Self> {
    let raw = match format.map(str::trim).filter(|f| !f.is_empty()) {
      Some(raw) => raw.to_string(),
      None => Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_lowercase())
        .ok_or_else(|| {
          ServiceError::Export(format!(
            "cannot infer the export format from the file name: {file}"
          ))
        })?,
    };

    match raw.to_lowercase().as_str() {
      "csv" => Ok(Self::Csv),
      "parquet" => Ok(Self::Parquet),
      "xlsx" => Ok(Self::Xlsx),
      other => Err(ServiceError::Export(format!(
        "unsupported export format: {other}"
      ))),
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

/// Separator candidates, one per dropdown item, **values only**.
///
/// The display name used to live here (`("逗号 ,", ...)`), which put a Chinese label inside the
/// service layer and made it impossible to translate. The UI now pairs each value with its
/// `Text::Separator*` entry, in this order.
pub const SEPARATOR_VALUES: [&str; 5] = [",", "|", ";", "^", "\t"];

/// Normalise a separator: empty means `None` (the writer default), >1 char is an error.
///
/// `writer::write_csv` only reads the first byte, so "comma + space" would silently
/// become a comma. Rejecting it beats letting the user guess.
pub fn normalize_separator(separator: Option<&str>) -> Result<Option<String>> {
  let Some(separator) = separator else {
    return Ok(None);
  };
  // The "tab" option may arrive as the two characters `\t`.
  let separator = if separator == "\\t" { "\t" } else { separator };
  let separator = separator.trim_matches(|c| c == ' ');

  if separator.is_empty() {
    return Ok(None);
  }

  let mut chars = separator.chars();
  let first = chars.next().expect("checked non-empty");
  if chars.next().is_some() {
    return Err(ServiceError::Export(format!(
      "separator must be one character: {separator:?}"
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
    // The old implementation succeeded silently here.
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
