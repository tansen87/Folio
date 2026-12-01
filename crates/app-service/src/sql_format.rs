//! 纯函数：SQL 格式化（迁移 `cmd.rs::format_sql`）。
//!
//! 迁移前后行为不变，只是从 `async` 命令变成同步方法——它本来就不需要
//! 异步，`async fn` 是 Tauri 命令签名的副产品。

use sqlformat::{FormatOptions, QueryParams};

pub struct SqlFormatter;

impl SqlFormatter {
  pub fn format(sql: &str) -> String {
    sqlformat::format(sql, &QueryParams::default(), &FormatOptions::default())
  }

  /// 执行结果被「分页包装」时要还原成原始语句再导出。
  ///
  /// 旧实现用 `select \* from \((.*?)\) ____ limit 500 offset 0` 剥离，缺了
  /// `?s`，遇到换行的 SQL 就静默放过；这里补上并用测试钉住行为。
  pub fn strip_paging_wrapper(sql: &str) -> std::borrow::Cow<'_, str> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
      regex::Regex::new(r"(?s)^\s*select \* from \((.*)\) ____ limit \d+ offset \d+\s*$")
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
}
