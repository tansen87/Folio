//! Pure functions for SQL formatting (port of `cmd.rs::format_sql`).

use sqlformat::{FormatOptions, QueryParams};

pub struct SqlFormatter;

impl SqlFormatter {
  pub fn format(sql: &str) -> String {
    sqlformat::format(sql, &QueryParams::default(), &FormatOptions::default())
  }

  /// Unwrap the paging wrapper so exports see the original statement.
  ///
  /// The wrapper carries the page window *and* a header sort (`... ____ order by "col" asc
  /// limit 500 offset 0`); both have to come off, otherwise the export would silently shrink to
  /// the current page.
  ///
  /// The old regex lacked `?s` and silently skipped multi-line SQL; fixed and pinned by tests.
  pub fn strip_paging_wrapper(sql: &str) -> std::borrow::Cow<'_, str> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
      regex::Regex::new(
        r"(?s)^\s*select \* from \((.*)\) ____(?:\s+order by .+?)?(?:\s+limit \d+)?(?:\s+offset \d+)?\s*$",
      )
      .expect("paging wrapper regex")
    });

    match re.captures(sql) {
      Some(caps) => std::borrow::Cow::Owned(caps[1].to_string()),
      None => std::borrow::Cow::Borrowed(sql),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::SqlFormatter;

  #[test]
  fn formats_select() {
    let out = SqlFormatter::format("select a,b from t where a=1");
    assert!(out.to_lowercase().contains("select"));
    assert!(out.contains('\n'), "formatted SQL should span lines: {out}");
  }

  #[test]
  fn strips_single_line_wrapper() {
    let sql = "select * from (select 1) ____ limit 500 offset 0";
    assert_eq!(SqlFormatter::strip_paging_wrapper(sql), "select 1");
  }

  #[test]
  fn strips_multiline_wrapper() {
    let sql = "select * from (\n  select 1\n) ____ limit 500 offset 1000";
    assert_eq!(SqlFormatter::strip_paging_wrapper(sql), "\n  select 1\n");
  }

  #[test]
  fn leaves_plain_sql_alone() {
    let sql = "select 1";
    assert_eq!(SqlFormatter::strip_paging_wrapper(sql), sql);
  }

  #[test]
  fn strips_order_by_on_the_wrapper() {
    // Header sort on a query result: the sort lives on the wrapper, not in the user's statement.
    let sql = r#"select * from (select 1) ____ order by "a" asc limit 500 offset 0"#;
    assert_eq!(SqlFormatter::strip_paging_wrapper(sql), "select 1");
  }

  #[test]
  fn strips_order_by_when_the_limit_is_off() {
    let sql = r#"select * from (select 1) ____ order by "a" desc"#;
    assert_eq!(SqlFormatter::strip_paging_wrapper(sql), "select 1");
  }
}
