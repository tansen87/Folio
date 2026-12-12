//! SQL execution history (design 0008): a JSON file next to `settings.json`.
//!
//! The history answers one question - "what did I run last time, and can I run it again" - so
//! it stores exactly what the list shows: the SQL, where it ran, when, how long it took, how
//! many rows came back, and whether it failed.
//!
//! Why its own file instead of `AppSettings`:
//!
//! - `settings.json` is meant to be hand-editable and small; 500 statements of user SQL do not
//!   belong in it, and one corrupt entry must not take the whole configuration down;
//! - the file is written after every run, while settings are written at interaction points -
//!   keeping them apart means a failed history write can never corrupt a saved session.
//!
//! Missing file, unreadable file, or junk in the file all mean "no history yet": the panel is a
//! convenience, and losing it must never block startup.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, ServiceError};

/// How many runs are kept. The list is scanned on every keystroke, and a statement is ~200
/// bytes, so 500 keeps both the file and the filter under a millisecond.
pub const HISTORY_LIMIT: usize = 500;

/// One executed statement, exactly as the sidebar row shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryEntry {
  /// The statement that ran (selection wins over the whole editor, as in `executable_sql`).
  pub sql: String,
  /// Data-source path, for telling two databases' histories apart.
  pub source: Option<String>,
  /// Unix milliseconds. Formatted for display by the UI layer, so the file stays portable.
  pub at_ms: i64,
  /// Engine-reported duration; for failures, the wall clock of the attempt.
  pub elapsed_ms: u64,
  /// Rows returned (0 for failures and for statements that return nothing).
  pub rows: usize,
  /// `false` when the run failed. Kept on purpose: "change one condition and retry" usually
  /// starts from a failed statement.
  pub ok: bool,
}

impl Default for HistoryEntry {
  fn default() -> Self {
    Self {
      sql: String::new(),
      source: None,
      at_ms: 0,
      elapsed_ms: 0,
      rows: 0,
      ok: true,
    }
  }
}

/// Insert a run at the top and enforce [`HISTORY_LIMIT`], dropping the oldest.
pub fn push(entries: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
  entries.insert(0, entry);
  entries.truncate(HISTORY_LIMIT);
}

/// Case-insensitive substring match over the SQL text. An empty query matches everything.
pub fn matches(entry: &HistoryEntry, query: &str) -> bool {
  let query = query.trim();
  query.is_empty() || entry.sql.to_lowercase().contains(&query.to_lowercase())
}

/// Number of entries matching `query`.
pub fn count_matches(entries: &[HistoryEntry], query: &str) -> usize {
  entries.iter().filter(|entry| matches(entry, query)).count()
}

/// File name of the history list, written next to the executable.
pub const HISTORY_FILE_NAME: &str = "folio_execute_history.json";

/// Reads and writes [`HISTORY_FILE_NAME`]. No gpui, no window: usable from tests.
#[derive(Debug, Clone)]
pub struct HistoryService {
  path: PathBuf,
}

impl HistoryService {
  /// The folder the running binary lives in, or `.` when the exe path is unavailable.
  ///
  /// History is per-copy-of-the-app rather than per-user: it is a scratch list of what this
  /// Folio did, and keeping it beside the exe (like the `.sql` export) means the whole record
  /// travels with the app and is gone when the folder is. A read-only install folder makes the
  /// save fail, which is logged and otherwise harmless - the panel keeps working for the
  /// session.
  pub fn app_dir() -> PathBuf {
    std::env::current_exe()
      .ok()
      .and_then(|exe| exe.parent().map(Path::to_path_buf))
      .unwrap_or_else(|| PathBuf::from("."))
  }

  /// `folio_execute_history.json` beside the executable.
  pub fn in_app_dir() -> Self {
    Self::in_dir(&Self::app_dir())
  }

  /// The history file inside `dir`. Tests point this at a temp folder so they never touch the
  /// developer's own build directory.
  pub fn in_dir(dir: &Path) -> Self {
    Self {
      path: dir.join(HISTORY_FILE_NAME),
    }
  }

  pub fn at(path: impl Into<PathBuf>) -> Self {
    Self { path: path.into() }
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  /// Newest first. Missing / corrupt / hand-edited files all read as "no history".
  pub fn load(&self) -> Vec<HistoryEntry> {
    let Ok(text) = std::fs::read_to_string(&self.path) else {
      return Vec::new();
    };
    match serde_json::from_str::<Vec<HistoryEntry>>(&text) {
      Ok(mut entries) => {
        entries.truncate(HISTORY_LIMIT);
        entries
      }
      Err(err) => {
        log::warn!(
          "读取执行历史失败, 从空列表开始({}): {err}",
          self.path.display()
        );
        Vec::new()
      }
    }
  }

  /// Atomic write (temp + rename), same shape as `SettingsService::save`: a half-written file
  /// never replaces a good one.
  pub fn save(&self, entries: &[HistoryEntry]) -> Result<()> {
    if let Some(parent) = self.path.parent() {
      std::fs::create_dir_all(parent).map_err(|e| ServiceError::io_at(parent, e))?;
    }
    let json = serde_json::to_string(entries)?;
    let tmp = self.path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| ServiceError::io_at(&tmp, e))?;
    if self.path.exists() {
      std::fs::remove_file(&self.path).map_err(|e| ServiceError::io_at(&self.path, e))?;
    }
    std::fs::rename(&tmp, &self.path).map_err(|e| ServiceError::io_at(&self.path, e))?;
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn entry(sql: &str, at_ms: i64, ok: bool) -> HistoryEntry {
    HistoryEntry {
      sql: sql.to_string(),
      source: Some("/data/a.duckdb".into()),
      at_ms,
      elapsed_ms: 38,
      rows: 12,
      ok,
    }
  }

  fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("folio-history-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
  }

  /// The list is newest-first and stops at the cap, so the file cannot grow without bound.
  #[test]
  fn push_keeps_newest_first_and_stops_at_the_cap() {
    let mut entries = Vec::new();
    for index in 0..(HISTORY_LIMIT + 5) {
      push(
        &mut entries,
        entry(&format!("select {index}"), index as i64, true),
      );
    }
    assert_eq!(entries.len(), HISTORY_LIMIT);
    assert_eq!(entries[0].sql, format!("select {}", HISTORY_LIMIT + 4));
    assert_eq!(entries[HISTORY_LIMIT - 1].sql, "select 5", "最旧的五条先丢");
  }

  #[test]
  fn filtering_is_case_insensitive_and_ignores_surrounding_space() {
    let entries = vec![
      entry("select * from Orders", 1, true),
      entry("select * from customers", 2, true),
      entry("update orders set x = 1", 3, false),
    ];
    assert_eq!(count_matches(&entries, ""), 3);
    assert_eq!(count_matches(&entries, " ORDER "), 2);
    assert_eq!(count_matches(&entries, "customer"), 1);
    assert_eq!(count_matches(&entries, "nothing"), 0);
  }

  #[test]
  fn round_trips_through_disk() {
    let svc = HistoryService::at(temp_path("roundtrip.json"));
    let entries = vec![
      entry("select 1", 1_700_000_000_000, true),
      entry("select 2", 1_700_000_001_000, false),
    ];
    svc.save(&entries).unwrap();
    assert_eq!(svc.load(), entries);
  }

  #[test]
  fn missing_or_corrupt_files_read_as_empty() {
    let missing = HistoryService::at(temp_path("absent.json"));
    assert!(missing.load().is_empty());

    let corrupt = temp_path("corrupt.json");
    std::fs::write(&corrupt, "{not json").unwrap();
    assert!(HistoryService::at(&corrupt).load().is_empty());
  }

  /// Hand-edited files can carry more than the cap; reading trims instead of trusting them.
  #[test]
  fn an_oversized_file_is_trimmed_on_read() {
    let entries: Vec<HistoryEntry> = (0..HISTORY_LIMIT + 10)
      .map(|index| entry(&format!("select {index}"), index as i64, true))
      .collect();
    let path = temp_path("oversized.json");
    std::fs::write(&path, serde_json::to_string(&entries).unwrap()).unwrap();
    assert_eq!(HistoryService::at(&path).load().len(), HISTORY_LIMIT);
  }

  /// The failure flag is part of the format: `ok: false` must survive, not rebuild as success.
  #[test]
  fn failed_runs_stay_marked_after_a_round_trip() {
    let svc = HistoryService::at(temp_path("failed.json"));
    let entries = vec![entry("update orders set x = 1", 5, false)];
    svc.save(&entries).unwrap();
    assert!(!svc.load()[0].ok);
  }

  /// The list sits in the app folder under its own name, not in the per-user config folder.
  #[test]
  fn history_file_is_named_and_placed_for_the_app_folder() {
    let svc = HistoryService::in_dir(Path::new("/tmp/folio"));
    assert_eq!(
      svc.path(),
      Path::new("/tmp/folio/folio_execute_history.json")
    );
  }
}
