//! Single error type (§8.2).
//!
//! Before the port, errors were `String`s: all an IPC boundary can carry. The UI now
//! renders different hints per kind (unsupported source / query failed / export failed),
//! so this is a `thiserror` enum the UI can `match` instead of parsing messages.
//!
//! **Language.** After design 0006 the `Display` impl is English and serves **logs only**: the
//! UI never shows it, it shows [`ServiceError::title`] (a translated heading) plus
//! [`ServiceError::detail`] (the engine's own words, untranslated). Keeping the log text
//! English means a missed call site shows up as English in an English UI - quiet - instead of
//! Chinese, which would look like a bug.

use std::borrow::Cow;
use std::path::Path;

use crate::i18n::{Locale, Text};

/// Validation failures with a fixed cause.
///
/// These used to be `ServiceError::Csv(String)` holding a finished Chinese sentence. The cause
/// is now a variant and the sentence is a translation, so the UI can say it in either language
/// without re-parsing anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
  #[error("path is empty")]
  PathEmpty,
  #[error("file does not exist")]
  FileMissing,
  #[error("table name is empty")]
  EmptyTable,
  #[error("quote must be one character")]
  QuoteLen,
}

impl InputError {
  /// The catalogue entry that phrases this failure for the user.
  pub fn text(self) -> Text {
    match self {
      Self::PathEmpty => Text::CsvPathEmpty,
      Self::FileMissing => Text::CsvFileMissing,
      Self::EmptyTable => Text::CsvTableEmpty,
      Self::QuoteLen => Text::CsvQuoteLen,
    }
  }
}

/// The error type shared by the whole service layer.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
  #[error("unsupported data source: {0}")]
  UnsupportedDialect(String),

  #[error("query failed: {0}")]
  Query(String),

  #[error("export failed: {0}")]
  Export(String),

  #[error("CSV import failed: {0}")]
  Csv(String),

  /// Checking for or downloading an update failed (network, HTTP, malformed manifest).
  #[error("update failed: {0}")]
  Update(String),

  /// The downloaded installer did not match the minisign signature.
  #[error("signature verification failed: {0}")]
  Signature(String),

  #[error("I/O error: {0}")]
  Io(#[from] std::io::Error),

  #[error("serialization failed: {0}")]
  Serde(#[from] serde_json::Error),

  #[error("no data source is open")]
  NoActiveSource,

  /// A validation failure with a known cause; the UI owns the wording.
  #[error("invalid input: {0}")]
  InvalidInput(InputError),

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

  /// A validation failure the UI phrases itself.
  pub fn invalid(input: InputError) -> Self {
    Self::InvalidInput(input)
  }

  /// Translated heading, e.g. `查询失败` / `Query failed`.
  pub fn title(&self) -> Text {
    match self {
      Self::UnsupportedDialect(_) => Text::UnsupportedSource,
      Self::Query(_) => Text::QueryFailed,
      Self::Export(_) => Text::ExportFailed,
      Self::Csv(_) | Self::InvalidInput(_) => Text::CsvImportFailed,
      Self::Update(_) => Text::UpdateCheckFailed,
      Self::Signature(_) => Text::UpdateSignatureFailed,
      Self::NoActiveSource => Text::NoSourceAvailable,
      Self::Io(_) | Self::Serde(_) | Self::Other(_) => Text::OperationFailed,
    }
  }

  /// The message **without** the heading.
  ///
  /// The query error block used to strip `"查询失败: "` off the front of this string - a parse
  /// that silently stops working the moment the prefix is translated. Callers render
  /// [`Self::title`] themselves and put this underneath it.
  pub fn detail(&self, locale: Locale) -> Cow<'_, str> {
    match self {
      Self::UnsupportedDialect(detail)
      | Self::Query(detail)
      | Self::Export(detail)
      | Self::Csv(detail)
      | Self::Update(detail)
      | Self::Signature(detail)
      | Self::Other(detail) => Cow::Borrowed(detail.as_str()),
      Self::Io(err) => Cow::Owned(err.to_string()),
      Self::Serde(err) => Cow::Owned(err.to_string()),
      Self::NoActiveSource => Cow::Borrowed(locale.text(Text::NoSourceAvailable)),
      Self::InvalidInput(err) => Cow::Borrowed(locale.text(err.text())),
    }
  }

  /// One line for the status bar or a notice.
  ///
  /// Validation failures are already a complete sentence ("CSV path is required"), so they are
  /// not prefixed; everything else reads `heading: detail`.
  pub fn message(&self, locale: Locale) -> String {
    match self {
      Self::InvalidInput(err) => locale.text(err.text()).to_string(),
      _ => locale.labelled(self.title(), &self.detail(locale)),
    }
  }
}

impl From<anyhow::Error> for ServiceError {
  fn from(err: anyhow::Error) -> Self {
    Self::Other(err.to_string())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn detail_drops_the_heading() {
    let err = ServiceError::Query("Parser Error: syntax error".into());
    assert_eq!(err.detail(Locale::En), "Parser Error: syntax error");
    // The heading is not part of the detail in either language.
    assert_eq!(err.title().get(Locale::ZhHans), "查询失败");
  }

  #[test]
  fn validation_errors_are_phrased_by_the_catalogue() {
    let err = ServiceError::invalid(InputError::PathEmpty);
    assert_eq!(err.message(Locale::ZhHans), "CSV 路径不能为空");
    assert_eq!(err.message(Locale::En), "CSV path is required");
  }

  #[test]
  fn messages_carry_a_heading_and_a_detail() {
    let err = ServiceError::Export("disk full".into());
    assert_eq!(err.message(Locale::ZhHans), "导出失败: disk full");
    assert_eq!(err.message(Locale::En), "Export failed: disk full");
  }

  #[test]
  fn no_active_source_needs_no_payload() {
    let err = ServiceError::NoActiveSource;
    assert_eq!(err.detail(Locale::ZhHans), "没有可用的数据源");
    assert_eq!(err.detail(Locale::En), "No data source available");
  }

  #[test]
  fn update_failures_have_their_own_headings() {
    let err = ServiceError::Update("connection timed out".into());
    assert_eq!(err.title().get(Locale::ZhHans), "检查更新失败");
    assert_eq!(err.detail(Locale::En), "connection timed out");

    let err = ServiceError::Signature("signature does not match".into());
    assert_eq!(err.title().get(Locale::ZhHans), "签名校验未通过");
    assert_eq!(err.detail(Locale::En), "signature does not match");
  }
}
