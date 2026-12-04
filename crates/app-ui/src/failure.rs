//! Why a query failed, in a form that survives a language switch (design 0006 §6).
//!
//! The error block and the result bar both need "what failed" *after* the service call
//! returned - sometimes minutes later, sometimes after the user changed the language. Storing
//! the rendered sentence, which is what the code did before, froze the text in one language and
//! forced the UI to strip a `"查询失败: "` prefix back off it with a string parse. That parse is
//! gone: the heading is a catalogue key and the detail is kept apart.

use app_service::ServiceError;
use app_service::i18n::{Locale, Text};

/// A failure that no longer carries its original error type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryFailure {
  /// The tab's data source is gone.
  NoSource,
  /// The editor holds nothing executable.
  NoSql,
  /// The result sub-tab could not be created.
  NoResultTab,
  /// The service failed; `detail` is its own message, never translated (§12).
  Service { detail: String },
}

impl QueryFailure {
  pub fn from_error(err: &ServiceError, locale: Locale) -> Self {
    Self::Service {
      detail: err.detail(locale).into_owned(),
    }
  }

  /// Heading of the error block. Always the same here: this *is* a query failure.
  pub fn title(&self) -> Text {
    Text::QueryFailed
  }

  /// The body; also the whole message in the table tab's single-line variant.
  pub fn detail(&self, locale: Locale) -> String {
    match self {
      Self::NoSource => locale.text(Text::NoSourceAvailable).to_string(),
      Self::NoSql => locale.text(Text::NoExecutableSql).to_string(),
      Self::NoResultTab => locale.text(Text::NoResultTab).to_string(),
      Self::Service { detail } => detail.clone(),
    }
  }

  /// The detail split into display lines.
  ///
  /// Two cleanups, both display-level: trim trailing spaces, and drop blank lines - DuckDB
  /// separates its message from the `LINE n:` context with one, and inside a four-line block
  /// that blank line is only spent height.
  pub fn lines(&self, locale: Locale) -> Vec<String> {
    self
      .detail(locale)
      .lines()
      .map(str::trim_end)
      .filter(|line| !line.trim().is_empty())
      .map(str::to_string)
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn lines_keep_the_engine_text_and_drop_blank_lines() {
    let failure = QueryFailure::Service {
      detail: "Parser Error: syntax error at or near \"sele\"\n\nLINE 1: sele".into(),
    };
    assert_eq!(
      failure.lines(Locale::En),
      vec![
        "Parser Error: syntax error at or near \"sele\"".to_string(),
        "LINE 1: sele".to_string(),
      ]
    );
  }

  #[test]
  fn our_own_failures_are_translated() {
    let failure = QueryFailure::NoSql;
    assert_eq!(failure.detail(Locale::ZhHans), "没有可执行的 SQL");
    assert_eq!(failure.detail(Locale::En), "Nothing to run");
    assert_eq!(failure.lines(Locale::ZhHans), vec!["没有可执行的 SQL"]);
  }

  #[test]
  fn the_engine_text_is_not_translated() {
    let failure = QueryFailure::Service {
      detail: "Binder Error: column id not found".into(),
    };
    assert_eq!(
      failure.detail(Locale::En),
      "Binder Error: column id not found"
    );
    assert_eq!(
      failure.detail(Locale::ZhHans),
      "Binder Error: column id not found"
    );
  }
}
