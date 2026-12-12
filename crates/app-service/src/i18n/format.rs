//! Text with arguments (design 0006 §4).
//!
//! These are functions, not a `{placeholder}` table, because the two languages disagree
//! about **word order**, not just about words: `第 1-500 行 · 共 1204 行` puts the total at
//! the end, `1-500 of 1204` puts it after `of`. A placeholder table cannot express that, and
//! a "missing argument" branch would have to either panic or leave `{total}` on screen -
//! both of which this codebase forbids. Functions move that check to the compiler.
//!
//! **Plurals.** English needs `1 table` / `2 tables`. Rather than ship a plural system for
//! two nouns, the counts below pick the form with an `if n == 1`; anything richer means the
//! catalogue should be replaced by `fluent`, not patched here (design §12).

use super::{LanguagePreference, Locale, Text};

impl Locale {
  /// `第 1-500 行 · 共 1204 行` / `1-500 of 1204`.
  pub fn row_range(self, start: usize, end: usize, total: usize) -> String {
    match self {
      Self::ZhHans => format!("第 {}-{} 行 · 共 {total} 行", start + 1, end),
      // No thousands separator: number localisation is explicitly out of scope (§12), and a
      // half-done version (English gets commas, Chinese does not) would read as a bug.
      Self::En => format!("{}-{} of {total}", start + 1, end),
    }
  }

  /// Footer count of a result: `共 1204 行` / `1204 rows`. `0` uses [`Text::ZeroRows`].
  pub fn row_total(self, total: usize) -> String {
    match self {
      Self::ZhHans => format!("共 {total} 行"),
      Self::En if total == 1 => "1 row".to_string(),
      Self::En => format!("{total} rows"),
    }
  }

  /// Query duration shown in the toolbar: `耗时 120 ms` / `120 ms`.
  pub fn elapsed(self, millis: u128) -> String {
    match self {
      Self::ZhHans => format!("耗时 {millis} ms"),
      Self::En => format!("{millis} ms"),
    }
  }

  /// Query tab title: `查询 2` / `Query 2`.
  pub fn query_tab(self, index: usize) -> String {
    match self {
      Self::ZhHans => format!("查询 {index}"),
      Self::En => format!("Query {index}"),
    }
  }

  /// Result sub-tab title: `结果 2` / `Result 2`.
  pub fn result_tab(self, seq: usize) -> String {
    match self {
      Self::ZhHans => format!("结果 {seq}"),
      Self::En => format!("Result {seq}"),
    }
  }

  /// Count on a source root row: `3 表` / `3 tables`.
  pub fn count_tables(self, count: usize) -> String {
    match self {
      Self::ZhHans => format!("{count} 表"),
      Self::En if count == 1 => "1 table".to_string(),
      Self::En => format!("{count} tables"),
    }
  }

  /// `12 文件` / `12 files` (a folder source).
  pub fn count_files(self, count: usize) -> String {
    match self {
      Self::ZhHans => format!("{count} 文件"),
      Self::En if count == 1 => "1 file".to_string(),
      Self::En => format!("{count} files"),
    }
  }

  /// `12 列` / `12 columns` (a single-file source and a schema row).
  pub fn count_columns(self, count: usize) -> String {
    match self {
      Self::ZhHans => format!("{count} 列"),
      Self::En if count == 1 => "1 column".to_string(),
      Self::En => format!("{count} columns"),
    }
  }

  /// Sidebar search result count: `3 个匹配` / `3 matches`.
  pub fn match_count(self, count: usize) -> String {
    match self {
      Self::ZhHans => format!("{count} 个匹配"),
      Self::En if count == 1 => "1 match".to_string(),
      Self::En => format!("{count} matches"),
    }
  }

  /// Sidebar source count: `2 个数据源` / `2 data sources`.
  pub fn source_count(self, count: usize) -> String {
    match self {
      Self::ZhHans => format!("{count} 个数据源"),
      Self::En if count == 1 => "1 data source".to_string(),
      Self::En => format!("{count} data sources"),
    }
  }

  /// History row meta: `12,480 行` / `12,480 rows`.
  ///
  /// Not [`Self::lines_label`] - that one says "lines" in English, which is editor talk, and a
  /// history row reports rows returned.
  pub fn history_rows(self, rows: usize) -> String {
    match self {
      Self::ZhHans => format!("{rows} 行"),
      Self::En if rows == 1 => "1 row".to_string(),
      Self::En => format!("{rows} rows"),
    }
  }

  /// Consequence line of the "clear history" confirmation: what will be lost, and that it is final.
  pub fn history_clear_body(self, count: usize) -> String {
    match self {
      Self::ZhHans => format!("将删除全部 {count} 条记录，无法恢复"),
      Self::En if count == 1 => "The single entry will be deleted. Cannot be undone.".to_string(),
      Self::En => format!("All {count} entries will be deleted. Cannot be undone."),
    }
  }

  /// `已导出 D:/…/history.sql` / `Exported D:/…/history.sql`.
  pub fn history_exported(self, path: &str) -> String {
    match self {
      Self::ZhHans => format!("已导出 {path}"),
      Self::En => format!("Exported {path}"),
    }
  }

  /// History head: `38 条 · 上限 500` / `38 entries · max 500`.  ///
  /// The cap rides along because the list silently drops the oldest entry when it is hit;
  /// stating the number is what keeps that from looking like data loss.
  pub fn history_count(self, count: usize, limit: usize) -> String {
    match self {
      Self::ZhHans => format!("{count} 条 · 上限 {limit}"),
      Self::En if count == 1 => format!("1 entry · max {limit}"),
      Self::En => format!("{count} entries · max {limit}"),
    }
  }

  /// Status after opening a source: `已打开 · 3 张表` / `Opened · 3 tables`.
  pub fn source_opened(self, tables: usize) -> String {
    match self {
      Self::ZhHans => format!("已打开 · {tables} 张表"),
      Self::En if tables == 1 => "Opened · 1 table".to_string(),
      Self::En => format!("Opened · {tables} tables"),
    }
  }

  /// `已关闭 a.duckdb` / `Closed a.duckdb`.
  pub fn source_closed(self, name: &str) -> String {
    match self {
      Self::ZhHans => format!("已关闭 {name}"),
      Self::En => format!("Closed {name}"),
    }
  }

  /// `正在读取 a.duckdb 的结构…` / `Reading a.duckdb…`.
  pub fn reading(self, name: &str) -> String {
    match self {
      Self::ZhHans => format!("正在读取 {name} 的结构…"),
      Self::En => format!("Reading {name}…"),
    }
  }

  /// `已导出 out.csv (120 ms)` / `Exported out.csv (120 ms)`.
  pub fn exported(self, path: &str, millis: u128) -> String {
    match self {
      Self::ZhHans => format!("已导出 {path} ({millis} ms)"),
      Self::En => format!("Exported {path} ({millis} ms)"),
    }
  }

  /// `title: detail` - the shape every failure message takes in the status bar and in notices.
  ///
  /// Only the title is translated; `detail` is whatever the engine or the OS said (§12).
  pub fn labelled(self, title: Text, detail: &str) -> String {
    format!("{}: {detail}", title.get(self))
  }

  /// Schema tab title: `users (结构)` / `users (structure)`.
  pub fn structure_title(self, name: &str) -> String {
    match self {
      Self::ZhHans => format!("{name} (结构)"),
      Self::En => format!("{name} (structure)"),
    }
  }

  /// Selected line count in the editor status: `12 行` / `12 lines`.
  pub fn lines_label(self, lines: usize) -> String {
    match self {
      Self::ZhHans => format!("{lines} 行"),
      Self::En if lines == 1 => "1 line".to_string(),
      Self::En => format!("{lines} lines"),
    }
  }

  /// One entry of the "rows per page" menu: `500 行` / `500 rows`.
  pub fn rows_per_page_option(self, rows: usize) -> String {
    self.row_total(rows)
  }

  /// Float precision option: `4 位小数` / `4 decimals`.
  pub fn float_digits(self, digits: usize) -> String {
    match self {
      Self::ZhHans => format!("{digits} 位小数"),
      Self::En if digits == 1 => "1 decimal".to_string(),
      Self::En => format!("{digits} decimals"),
    }
  }

  /// Theme menu entry for "follow the system": `跟随系统 · 深色` / `System · Dark`.
  ///
  /// Mirrors [`Self::system_choice`]: "follow the system" alone does not say what you are
  /// looking at right now, and the theme has no other place to show the resolved side.
  pub fn system_theme_choice(self, is_dark: bool) -> String {
    let resolved = self.text(if is_dark { Text::Dark } else { Text::Light });
    format!("{} · {resolved}", self.text(Text::FollowSystem))
  }

  /// Theme button tooltip: `主题: 跟随系统 · 深色` / `Theme: System · Dark`.
  pub fn theme_tooltip(
    self,
    preference: crate::settings::ThemePreference,
    is_dark: bool,
  ) -> String {
    use crate::settings::ThemePreference;
    let current = match preference {
      ThemePreference::System => self.system_theme_choice(is_dark),
      ThemePreference::Light => self.text(Text::Light).to_string(),
      ThemePreference::Dark => self.text(Text::Dark).to_string(),
    };
    format!("{}: {current}", self.text(Text::Theme))
  }

  /// Where the import will write: `目标库: /data/a.duckdb` / `Output: /data/a.duckdb`.
  pub fn target_db(self, path: &str) -> String {
    match self {
      Self::ZhHans => format!("目标库: {path}"),
      Self::En => format!("Output: {path}"),
    }
  }

  /// The "follow system" menu entry: `跟随系统 · 简体中文` / `System · 简体中文`.
  ///
  /// Kit's `PopupMenuItem` has no sub-label slot, so the resolved language rides in the label.
  /// The language name is an endonym either way, which is what the design cares about: someone
  /// who landed in the wrong language has to recognise their own entry.
  pub fn system_choice(self, resolved: Locale) -> String {
    format!("{} · {}", self.text(Text::FollowSystem), resolved.endonym())
  }

  /// Language button tooltip: `语言: 跟随系统` / `Language: System`.
  ///
  /// The part after the colon keeps the same rule - translated prefix, untranslated name.
  pub fn language_tooltip(self, preference: LanguagePreference) -> String {
    let name = match preference {
      LanguagePreference::System => self.text(Text::FollowSystem).to_string(),
      LanguagePreference::ZhHans => Locale::ZhHans.endonym().to_string(),
      LanguagePreference::En => Locale::En.endonym().to_string(),
    };
    format!("{}: {name}", self.text(Text::Language))
  }

  /// Bell tooltip: `通知 · 3 条未读` / `Notifications · 3 unread`, or just the noun when read.
  pub fn notifications_tooltip(self, unread: usize) -> String {
    match self {
      Self::ZhHans if unread > 0 => format!("通知 · {unread} 条未读"),
      Self::En if unread > 0 => format!("Notifications · {unread} unread"),
      _ => self.text(Text::Notifications).to_string(),
    }
  }

  /// Coarse "when" for a notification row.
  ///
  /// Deliberately coarse: this is a 50-entry list, not a calendar.
  pub fn relative_time(self, seconds: u64) -> String {
    if seconds <= 30 {
      return self.text(Text::JustNow).to_string();
    }
    if seconds < 60 {
      return self.text(Text::LessThanAMinute).to_string();
    }
    match self {
      Self::ZhHans => match seconds {
        s if s < 3_600 => format!("{} 分钟前", s / 60),
        s if s < 86_400 => format!("{} 小时前", s / 3_600),
        s => format!("{} 天前", s / 86_400),
      },
      Self::En => match seconds {
        s if s < 3_600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3_600),
        s => format!("{} d ago", s / 86_400),
      },
    }
  }

  /// Existing -> new version, shown in the update panel and its tooltip.
  ///
  /// Chinese states the direction in words; English is short enough for an arrow.
  pub fn update_available(self, current: &str, next: &str) -> String {
    match self {
      Self::ZhHans => format!("当前 {current}, 可更新到 {next}"),
      Self::En => format!("{current} → {next}"),
    }
  }

  /// Download progress in MB: `18.4 / 29.7 MB`, or just the transferred amount when the
  /// server sent no `Content-Length` (design 0007: never `18.4 / 0 MB`).
  pub fn download_progress(self, done: u64, total: Option<u64>) -> String {
    let to_mb = |bytes: u64| bytes as f64 / (1024. * 1024.);
    match (self, total) {
      (Self::ZhHans, Some(total)) | (Self::En, Some(total)) => {
        format!("{:.1} / {:.1} MB", to_mb(done), to_mb(total))
      }
      (Self::ZhHans, None) | (Self::En, None) => format!("{:.1} MB", to_mb(done)),
    }
  }

  /// `上次检查: 2 分钟前` / `Last checked: 2 min ago`.
  pub fn last_checked(self, seconds: u64) -> String {
    match self {
      Self::ZhHans => format!("上次检查: {}", self.relative_time(seconds)),
      Self::En => format!("Last checked: {}", self.relative_time(seconds)),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn row_range_puts_the_total_where_each_language_wants_it() {
    assert_eq!(
      Locale::ZhHans.row_range(0, 500, 1204),
      "第 1-500 行 · 共 1204 行"
    );
    assert_eq!(Locale::En.row_range(0, 500, 1204), "1-500 of 1204");
  }

  #[test]
  fn counts_use_the_singular_form_in_english() {
    assert_eq!(Locale::En.count_tables(1), "1 table");
    assert_eq!(Locale::En.count_tables(3), "3 tables");
    assert_eq!(Locale::En.count_columns(1), "1 column");
    assert_eq!(Locale::En.row_total(1), "1 row");
    // Chinese has no plural marker, so the same suffix is correct for both.
    assert_eq!(Locale::ZhHans.count_tables(1), "1 表");
  }

  #[test]
  fn a_failure_reads_as_title_colon_detail() {
    assert_eq!(
      Locale::ZhHans.labelled(Text::ExportFailed, "nope"),
      "导出失败: nope"
    );
    assert_eq!(
      Locale::En.labelled(Text::ExportFailed, "nope"),
      "Export failed: nope"
    );
  }

  #[test]
  fn relative_time_has_the_same_buckets_in_both_languages() {
    assert_eq!(Locale::ZhHans.relative_time(5), "刚刚");
    assert_eq!(Locale::En.relative_time(5), "just now");
    assert_eq!(Locale::ZhHans.relative_time(45), "不到 1 分钟前");
    assert_eq!(Locale::En.relative_time(45), "less than a minute ago");
    assert_eq!(Locale::ZhHans.relative_time(180), "3 分钟前");
    assert_eq!(Locale::En.relative_time(180), "3 min ago");
    assert_eq!(Locale::ZhHans.relative_time(7_200), "2 小时前");
    assert_eq!(Locale::En.relative_time(172_800), "2 d ago");
  }

  #[test]
  fn elapsed_drops_the_label_in_english() {
    assert_eq!(Locale::ZhHans.elapsed(120), "耗时 120 ms");
    assert_eq!(Locale::En.elapsed(120), "120 ms");
  }

  #[test]
  fn the_language_menu_names_are_endonyms() {
    assert_eq!(
      Locale::ZhHans.system_choice(Locale::En),
      "跟随系统 · English"
    );
    assert_eq!(
      Locale::En.system_choice(Locale::ZhHans),
      "System · 简体中文"
    );
    // Tooltip follows the same rule: translated prefix, untranslated name.
    assert_eq!(
      Locale::ZhHans.language_tooltip(LanguagePreference::System),
      "语言: 跟随系统"
    );
    assert_eq!(
      Locale::En.language_tooltip(LanguagePreference::ZhHans),
      "Language: 简体中文"
    );
    assert_eq!(
      Locale::En.language_tooltip(LanguagePreference::En),
      "Language: English"
    );
  }

  #[test]
  fn tab_titles_are_numbered_per_language() {
    assert_eq!(Locale::ZhHans.query_tab(2), "查询 2");
    assert_eq!(Locale::En.query_tab(2), "Query 2");
    assert_eq!(Locale::ZhHans.result_tab(1), "结果 1");
    assert_eq!(Locale::En.result_tab(1), "Result 1");
  }

  #[test]
  fn update_versions_read_naturally_in_both_languages() {
    assert_eq!(
      Locale::ZhHans.update_available("v0.1.0", "v0.2.0"),
      "当前 v0.1.0, 可更新到 v0.2.0"
    );
    assert_eq!(
      Locale::En.update_available("v0.1.0", "v0.2.0"),
      "v0.1.0 → v0.2.0"
    );
  }

  #[test]
  fn download_progress_never_reports_a_zero_total() {
    let total = 30 * 1024 * 1024;
    let done = total / 2;
    assert_eq!(
      Locale::ZhHans.download_progress(done, Some(total)),
      "15.0 / 30.0 MB"
    );
    // No `Content-Length`: report only what arrived.
    assert_eq!(Locale::En.download_progress(done, None), "15.0 MB");
  }

  #[test]
  fn last_checked_reuses_the_relative_buckets() {
    assert_eq!(Locale::ZhHans.last_checked(120), "上次检查: 2 分钟前");
    assert_eq!(Locale::En.last_checked(120), "Last checked: 2 min ago");
  }
}
