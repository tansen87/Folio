//! Settings persistence: a JSON file instead of `tauri-plugin-store` (§5.1, §8.6).
//!
//! Settings used to live in the WebView's localStorage / IndexedDB, unreadable from
//! outside the process. They now live in `dirs::config_dir()/folio/settings.json`:
//!
//! - missing file -> [`AppSettings::default`], and **no** write, so read-only dirs still start;
//! - corrupt file -> log and fall back to defaults, never blocking startup;
//! - missing fields -> `serde(default)` fills them, so old files still deserialise;
//! - pre-rename `<config_dir>/duckling/settings.json` -> read once while the new file does not
//!   exist yet, so the 2026-12 rename does not cost the user their session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dialect::DialectPayload;
use crate::error::{Result, ServiceError};
use crate::i18n::LanguagePreference;

/// Theme preference. `System` needs the UI to follow platform appearance changes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
  Light,
  Dark,
  #[default]
  System,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CsvSettings {
  pub delimiter: Option<String>,
  pub quote: Option<String>,
  pub escape: Option<String>,
  pub new_line: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorTheme {
  pub light: String,
  pub dark: String,
}

impl Default for EditorTheme {
  fn default() -> Self {
    Self {
      light: "vitesse-light".into(),
      dark: "vitesse-dark".into(),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
  pub provider: String,
  pub api_key: String,
  pub base_url: String,
  pub model: String,
  pub max_history: usize,
}

impl Default for AiSettings {
  fn default() -> Self {
    Self {
      provider: "glm".into(),
      api_key: String::new(),
      base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
      model: "glm-4-flash".into(),
      max_history: 10,
    }
  }
}

/// Tab kind. Mirrors the UI's `TabKind` but **without** `Schema`: a schema tab has no
/// stable target after a restart (the schema may be gone), so it restores as a plain
/// table tab. Only tables and queries are distinguished here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionTabKind {
  #[default]
  Table,
  Query,
}

/// One remembered tab (query results are not persisted).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionTab {
  pub kind: SessionTabKind,
  /// Index into `SessionState::sources`.
  ///
  /// Deliberately not `db_id`: that is generated per open order (`db-1` / `db-2`) and
  /// gets renumbered on restart; only the index lines up with the restored order.
  pub source: usize,
  /// Table name / schema prefix (`main.*`) / empty for query tabs.
  pub target: String,
  pub schema: Option<String>,
  pub display_name: String,
  /// SQL text of a query tab. Empty for table tabs.
  pub sql: String,
}

/// Last session: which sources were open and which tabs existed, restored at startup.
///
/// **Configuration only** - no results, no scroll offsets. Results are cheap to re-run
/// and hundreds of thousands of rows have no business in a config file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
  /// Sources in the order they were opened.
  pub sources: Vec<DialectPayload>,
  /// Source to activate after startup (index into `sources`).
  pub active_source: Option<usize>,
  pub tabs: Vec<SessionTab>,
  /// Tab to activate after startup (index into `tabs`).
  pub active_tab: Option<usize>,
}

impl SessionState {
  pub fn is_empty(&self) -> bool {
    self.sources.is_empty()
  }

  /// Clean up bad data: drop pathless / duplicate sources, clamp out-of-range indices,
  /// and drop tabs pointing at a source that is no longer present.
  ///
  /// The file may have been hand-edited, written by an older version, or point at
  /// deleted files; none of that may panic startup or open an empty shell source.
  pub fn normalized(mut self) -> Self {
    let mut index_of: HashMap<String, usize> = HashMap::new();
    let mut remap: Vec<Option<usize>> = Vec::with_capacity(self.sources.len());
    let mut sources: Vec<DialectPayload> = Vec::with_capacity(self.sources.len());

    for payload in std::mem::take(&mut self.sources) {
      if payload
        .path
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty)
      {
        // No path means `:memory:`, which is pointless to remember: a new empty db each run.
        remap.push(None);
        continue;
      }
      let key = payload.key();
      if let Some(&existing) = index_of.get(&key) {
        remap.push(Some(existing));
        continue;
      }
      index_of.insert(key, sources.len());
      remap.push(Some(sources.len()));
      sources.push(payload);
    }

    self.reindex(sources, remap);
    self
  }

  /// Drop entries whose file is gone, returning the dropped paths.
  ///
  /// Covers deleted / moved files and unmounted network drives. Skipping silently beats
  /// one "open failed" dialog per entry; callers can use the return value in the status bar.
  pub fn retain_existing(&mut self) -> Vec<String> {
    let mut missing = Vec::new();
    let mut remap: Vec<Option<usize>> = Vec::with_capacity(self.sources.len());
    let mut sources: Vec<DialectPayload> = Vec::with_capacity(self.sources.len());

    for payload in std::mem::take(&mut self.sources) {
      let exists = payload
        .path
        .as_deref()
        .map(|path| Path::new(path).exists())
        .unwrap_or(false);
      if exists {
        remap.push(Some(sources.len()));
        sources.push(payload);
      } else {
        remap.push(None);
        if let Some(path) = payload.path {
          missing.push(path);
        }
      }
    }

    if !missing.is_empty() {
      self.reindex(sources, remap);
    } else {
      // Nothing dropped: put the vector back instead of rebuilding it.
      self.sources = sources;
    }
    missing
  }

  /// Rebuild sources and tabs from `remap` (old index -> new index).
  fn reindex(&mut self, sources: Vec<DialectPayload>, remap: Vec<Option<usize>>) {
    let active_source = self
      .active_source
      .and_then(|index| remap.get(index).copied().flatten());

    let mut tab_remap: Vec<Option<usize>> = Vec::with_capacity(self.tabs.len());
    let mut tabs: Vec<SessionTab> = Vec::with_capacity(self.tabs.len());
    for mut tab in std::mem::take(&mut self.tabs) {
      match remap.get(tab.source).copied().flatten() {
        Some(source) => {
          tab.source = source;
          tab_remap.push(Some(tabs.len()));
          tabs.push(tab);
        }
        None => tab_remap.push(None),
      }
    }

    let active_tab = self
      .active_tab
      .and_then(|index| tab_remap.get(index).copied().flatten());

    self.sources = sources;
    self.active_source = active_source;
    self.tabs = tabs;
    self.active_tab = active_tab;
  }
}

/// Application settings. One-to-one with `defaultSettings` in the old `stores/setting.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
  /// Float display precision (the precision switch of `DataViewToolbar`).
  pub precision: usize,
  pub table_font_family: String,
  pub main_font_family: String,
  pub table_render: String,
  pub auto_update: bool,
  pub proxy: Option<String>,
  pub debug: Option<String>,
  pub csv: CsvSettings,
  pub editor_theme: EditorTheme,
  pub ai: AiSettings,
  pub theme: ThemePreference,
  /// UI language. Old files have no field, which `serde(default)` turns into `System`.
  pub language: LanguagePreference,
  /// Whether to round floats to that precision; on by default before the port.
  pub beautify: bool,
  /// Rows per page, matching the old `perPage` default.
  pub per_page: usize,
  /// Width of the source-tree sidebar, in logical pixels.
  ///
  /// The split used to be fixed at 272 px. It is now dragged by the divider between the tree
  /// and the work area, and a width the user chose is a workflow preference, so it is stored
  /// here. The view clamps it before use: this value may come from a hand-edited file, and an
  /// older window may have been much narrower.
  pub sidebar_width: f32,
  /// Last session. Missing (old config files) means empty, i.e. restore nothing.
  pub session: SessionState,
}

impl Default for AppSettings {
  fn default() -> Self {
    Self {
      precision: 2,
      table_font_family: "Consolas".into(),
      main_font_family: DEFAULT_MAIN_FONT.to_string(),
      table_render: "canvas".into(),
      auto_update: false,
      proxy: None,
      debug: None,
      csv: CsvSettings::default(),
      editor_theme: EditorTheme::default(),
      ai: AiSettings::default(),
      theme: ThemePreference::default(),
      language: LanguagePreference::default(),
      beautify: true,
      per_page: 500,
      sidebar_width: DEFAULT_SIDEBAR_WIDTH,
      session: SessionState::default(),
    }
  }
}

/// Comfortable sidebar width before the user drags it: the value the shell shipped with while
/// the split was fixed.
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 272.;

/// The old `defaultSettings.main_font_family` was a 4-entry CSS font stack; GPUI takes a
/// single family, so this narrows it to the fonts actually available per platform.
const DEFAULT_MAIN_FONT: &str = if cfg!(target_os = "windows") {
  "Segoe UI"
} else if cfg!(target_os = "macos") {
  "PingFang SC"
} else {
  "Noto Sans CJK SC"
};

impl AppSettings {
  /// Merge with defaults, so new fields get today's values when an old file lacks them.
  pub fn merged_with_defaults(self) -> Self {
    self
  }
}

/// Settings service: owns the path and does the reading and writing.
#[derive(Debug, Clone)]
pub struct SettingsService {
  path: PathBuf,
  /// Pre-rename location, consulted only while [`Self::path`] does not exist yet. Saves always
  /// go to `path`, so the first write finishes the move instead of writing back to the old spot.
  legacy: Option<PathBuf>,
}

impl SettingsService {
  /// Default location: `<config_dir>/folio/settings.json`.
  pub fn with_default_path() -> Self {
    let base = dirs::config_dir()
      .or_else(dirs::home_dir)
      .unwrap_or_else(|| PathBuf::from("."));
    Self {
      path: base.join("folio").join("settings.json"),
      legacy: Some(base.join("duckling").join("settings.json")),
    }
  }

  pub fn at(path: impl Into<PathBuf>) -> Self {
    Self {
      path: path.into(),
      legacy: None,
    }
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  /// Where reads come from: the configured path, or the pre-rename file while that is still the
  /// only copy. Once `path` exists it always wins, so the migration happens exactly once.
  fn source_path(&self) -> &Path {
    if self.path.exists() {
      return &self.path;
    }
    match self.legacy.as_deref() {
      Some(legacy) if legacy.exists() => {
        log::info!(
          "沿用改名前的设置({}), 下次保存写入 {}",
          legacy.display(),
          self.path.display()
        );
        legacy
      }
      _ => &self.path,
    }
  }

  /// Read settings. A missing file yields defaults; a parse failure yields defaults plus a log.
  ///
  /// Failures stay observable: rather than return `(settings, Option<Error>)`, this logs a
  /// warning and [`Self::load_strict`] exists for callers that need the error.
  pub fn load(&self) -> AppSettings {
    match self.load_strict() {
      Ok(settings) => settings,
      Err(ServiceError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
        AppSettings::default()
      }
      Err(err) => {
        log::warn!(
          "读取设置失败, 使用默认值({}): {err}",
          self.source_path().display()
        );
        AppSettings::default()
      }
    }
  }

  /// Strict read: a missing file is an error. Used by tests and config import.
  pub fn load_strict(&self) -> Result<AppSettings> {
    let source = self.source_path();
    let text = std::fs::read_to_string(source).map_err(|e| ServiceError::io_at(source, e))?;
    let settings: AppSettings = serde_json::from_str(&text)?;
    Ok(settings)
  }

  /// Atomic write: temp file then rename, so a half-written file never replaces a good one.
  pub fn save(&self, settings: &AppSettings) -> Result<()> {
    if let Some(parent) = self.path.parent() {
      std::fs::create_dir_all(parent).map_err(|e| ServiceError::io_at(parent, e))?;
    }

    let json = serde_json::to_string_pretty(settings)?;
    let tmp = self.path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| ServiceError::io_at(&tmp, e))?;

    // On Windows, renaming onto an existing file fails, so remove the target first.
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

  fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("folio-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
  }

  #[test]
  fn inherits_settings_from_the_pre_rename_location() {
    let base = std::env::temp_dir().join(format!("folio-settings-{}-legacy", std::process::id()));
    let old = base.join("duckling").join("settings.json");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, r#"{"precision": 3}"#).unwrap();

    let new = base.join("folio").join("settings.json");
    let svc = SettingsService {
      path: new.clone(),
      legacy: Some(old.clone()),
    };
    assert_eq!(svc.load().precision, 3, "改名后要继承旧路径的配置");

    // The first save must land on the new path: that is what completes the move.
    svc.save(&svc.load()).unwrap();
    assert!(new.exists(), "保存必须写到新路径");
    assert_eq!(SettingsService::at(&new).load().precision, 3);

    // With the new file in place, the old one no longer wins even if it changes.
    std::fs::write(&old, r#"{"precision": 7}"#).unwrap();
    assert_eq!(svc.load().precision, 3);
  }

  #[test]
  fn defaults_match_tauri_values() {
    let s = AppSettings::default();
    // Deliberate divergence from the Tauri build: floats show 2 decimals by default.
    assert_eq!(s.precision, 2);
    assert_eq!(s.per_page, 500);
    assert_eq!(s.table_font_family, "Consolas");
    assert!(s.beautify);
    assert_eq!(s.theme, ThemePreference::System);
    assert_eq!(s.language, LanguagePreference::System);
  }

  #[test]
  fn language_survives_round_trip() {
    let svc = SettingsService::at(temp_path("language.json"));
    let settings = AppSettings {
      language: LanguagePreference::En,
      ..AppSettings::default()
    };
    svc.save(&settings).unwrap();
    assert_eq!(svc.load().language, LanguagePreference::En);
  }

  #[test]
  fn old_files_without_language_follow_the_system() {
    let path = temp_path("no-language.json");
    std::fs::write(&path, r#"{"precision": 2}"#).unwrap();
    assert_eq!(
      SettingsService::at(&path).load().language,
      LanguagePreference::System
    );
  }

  #[test]
  fn language_serialises_as_snake_case() {
    // The on-disk name is part of the file format: "zh_hans", not "ZhHans".
    let json = serde_json::to_string(&AppSettings {
      language: LanguagePreference::ZhHans,
      ..AppSettings::default()
    })
    .unwrap();
    assert!(json.contains(r#""language":"zh_hans""#), "{json}");
  }

  #[test]
  fn missing_file_falls_back_to_defaults() {
    let svc = SettingsService::at(temp_path("absent.json"));
    assert_eq!(svc.load(), AppSettings::default());
    assert!(svc.load_strict().is_err());
  }

  #[test]
  fn round_trips_through_disk() {
    let svc = SettingsService::at(temp_path("roundtrip.json"));
    let settings = AppSettings {
      precision: 2,
      theme: ThemePreference::Dark,
      ..AppSettings::default()
    };
    svc.save(&settings).unwrap();
    assert_eq!(svc.load(), settings);
  }

  #[test]
  fn partial_json_keeps_defaults_for_missing_fields() {
    let path = temp_path("partial.json");
    std::fs::write(&path, r#"{"precision": 6}"#).unwrap();
    let settings = SettingsService::at(&path).load();
    assert_eq!(settings.precision, 6);
    assert_eq!(settings.per_page, AppSettings::default().per_page);
    assert_eq!(settings.ai.model, AppSettings::default().ai.model);
    // Old config files have no `session` field: that means "restore nothing", not a parse error.
    assert!(settings.session.is_empty());
  }

  #[test]
  fn session_survives_round_trip() {
    let svc = SettingsService::at(temp_path("session.json"));
    let settings = AppSettings {
      session: SessionState {
        sources: vec![
          DialectPayload::duckdb("/data/a.duckdb"),
          DialectPayload::folder("/data/csv"),
        ],
        active_source: Some(1),
        tabs: vec![SessionTab {
          kind: SessionTabKind::Table,
          source: 0,
          target: "main.t".into(),
          schema: Some("main".into()),
          display_name: "t".into(),
          sql: String::new(),
        }],
        active_tab: Some(0),
      },
      ..AppSettings::default()
    };
    svc.save(&settings).unwrap();
    assert_eq!(svc.load(), settings);
  }

  #[test]
  fn session_normalization_drops_memory_and_duplicates() {
    let memory = DialectPayload {
      dialect: "duckdb".into(),
      path: None,
      cwd: None,
    };
    let a = DialectPayload::duckdb("/a.duckdb");
    let b = DialectPayload::folder("/dir");

    let session = SessionState {
      sources: vec![memory, a.clone(), a.clone(), b.clone()],
      active_source: Some(3),
      tabs: vec![
        // Points at a dropped `:memory:` source; drop the tab.
        SessionTab {
          source: 0,
          target: "ghost".into(),
          ..SessionTab::default()
        },
        // Duplicate target; remap to the first occurrence.
        SessionTab {
          source: 2,
          target: "main.t".into(),
          ..SessionTab::default()
        },
      ],
      active_tab: Some(1),
    }
    .normalized();

    assert_eq!(session.sources, vec![a, b]);
    assert_eq!(session.active_source, Some(1));
    assert_eq!(session.tabs.len(), 1);
    assert_eq!(session.tabs[0].source, 0);
    assert_eq!(session.tabs[0].target, "main.t");
    assert_eq!(session.active_tab, Some(0));
  }

  #[test]
  fn session_drops_missing_paths_and_remaps_tabs() {
    let existing = temp_path("session-exists.duckdb");
    std::fs::write(&existing, b"").unwrap();
    let gone = temp_path("session-gone.duckdb");
    let existing = existing.to_string_lossy().to_string();
    let gone = gone.to_string_lossy().to_string();

    let mut session = SessionState {
      sources: vec![
        DialectPayload::duckdb(existing.clone()),
        DialectPayload::duckdb(gone.clone()),
      ],
      active_source: Some(1),
      tabs: vec![
        SessionTab {
          source: 1,
          target: "gone_table".into(),
          ..SessionTab::default()
        },
        SessionTab {
          kind: SessionTabKind::Query,
          source: 0,
          target: String::new(),
          sql: "select 1".into(),
          ..SessionTab::default()
        },
      ],
      active_tab: Some(0),
    };

    let dropped = session.retain_existing();
    assert_eq!(dropped, vec![gone]);
    assert_eq!(session.sources.len(), 1);
    assert_eq!(session.sources[0].path.as_deref(), Some(existing.as_str()));
    assert_eq!(session.active_source, None);
    assert_eq!(session.tabs.len(), 1);
    assert_eq!(session.tabs[0].source, 0);
    assert_eq!(session.tabs[0].sql, "select 1");
    assert_eq!(session.active_tab, None);
  }

  #[test]
  fn session_with_all_paths_present_keeps_indices() {
    let existing = temp_path("session-kept.duckdb");
    std::fs::write(&existing, b"").unwrap();

    let mut session = SessionState {
      sources: vec![DialectPayload::duckdb(
        existing.to_string_lossy().to_string(),
      )],
      active_source: Some(0),
      tabs: vec![SessionTab::default()],
      active_tab: Some(0),
    };
    assert!(session.retain_existing().is_empty());
    assert_eq!(session.active_source, Some(0));
    assert_eq!(session.active_tab, Some(0));
    assert_eq!(session.tabs[0].source, 0);
  }

  #[test]
  fn corrupt_file_does_not_panic() {
    let path = temp_path("corrupt.json");
    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(SettingsService::at(&path).load(), AppSettings::default());
  }
}
