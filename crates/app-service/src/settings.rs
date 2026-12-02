//! 设置持久化：JSON 文件替代 `tauri-plugin-store`（§5.1、§8.6）。
//!
//! 迁移前设置存在 WebView 的 `localStorage` / IndexedDB 里，进程外不可读。
//! 现在落到 `dirs::config_dir()/duckling/settings.json`：
//!
//! - 文件缺失 → 用 [`AppSettings::default`] 并**不**立刻写盘，避免只读目录下启动失败；
//! - 文件损坏 → 记日志后回退默认值，不阻塞启动（用户还能从界面里改回来）；
//! - 字段缺省 → `serde(default)` 逐字段兜底，旧版本文件可直接反序列化。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dialect::DialectPayload;
use crate::error::{Result, ServiceError};

/// 主题偏好。`System` 需要 UI 层订阅平台外观变化。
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

/// 标签页种类。与 UI 的 `TabKind` 一一对应，但**不含** `Schema`：结构标签
/// 在重启后没有稳定的打开目标（schema 可能被删），恢复成普通表标签即可，
/// 因此这里只区分「表」与「查询」。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionTabKind {
  #[default]
  Table,
  Query,
}

/// 一个被记住的标签（不含查询结果）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionTab {
  pub kind: SessionTabKind,
  /// `SessionState::sources` 的下标。
  ///
  /// 刻意不存 `db_id`：它是运行期按打开顺序生成的（`db-1` / `db-2`），
  /// 重启后会重排，只有下标能跟着恢复后的顺序对上。
  pub source: usize,
  /// 表名 / schema 前缀（`main.*`）/ 空（查询标签）。
  pub target: String,
  pub schema: Option<String>,
  pub display_name: String,
  /// 查询标签的 SQL 文本。表标签为空。
  pub sql: String,
}

/// 上次会话：启动时恢复「打开过哪些数据源、开了哪些标签」。
///
/// 只保存**配置**，不保存查询结果与滚动位置——结果是一次性的，重启后重查
/// 更便宜，也避免把几十万行数据写进配置文件。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
  /// 按打开顺序记录的数据源。
  pub sources: Vec<DialectPayload>,
  /// 启动后激活哪个数据源（`sources` 下标）。
  pub active_source: Option<usize>,
  pub tabs: Vec<SessionTab>,
  /// 启动后激活哪个标签（`tabs` 下标）。
  pub active_tab: Option<usize>,
}

impl SessionState {
  pub fn is_empty(&self) -> bool {
    self.sources.is_empty()
  }

  /// 清理脏数据：丢掉没有路径 / 重复的数据源，修正越界的下标，
  /// 并丢弃指向已失效数据源的标签。
  ///
  /// 配置文件可能被手改、被旧版本写入、或指向已删除的文件，这些情况都
  /// 不能让启动流程 panic 或打开一个空壳数据源。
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
        // 无路径 = `:memory:`。记住它没有意义：重启后是另一个空库。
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

  /// 丢掉磁盘上已经不存在的条目，返回被丢弃的路径。
  ///
  /// 文件被删 / 被移到别处 / 网络驱动器未挂载都属于这种情况。静默跳过比
  /// 启动后逐个弹「打开失败」要好，调用方可以用返回值在状态栏说明一句。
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
      // 没有丢弃项时把刚 take 走的原样放回，避免无谓的重建。
      self.sources = sources;
    }
    missing
  }

  /// 按 `remap`（旧下标 → 新下标）重建数据源与标签。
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

/// 应用设置。字段与迁移前 `stores/setting.ts` 的 `defaultSettings` 一一对应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
  /// 浮点显示精度（`DataViewToolbar` 的精度开关）。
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
  /// 表格是否按精度美化浮点，迁移前默认开启。
  pub beautify: bool,
  /// 每页行数上限，与 Tauri 版 `perPage` 默认值一致。
  pub per_page: usize,
  /// 上次会话。字段缺省（旧配置文件）时是空会话，等价于「不恢复」。
  pub session: SessionState,
}

impl Default for AppSettings {
  fn default() -> Self {
    Self {
      precision: 4,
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
      beautify: true,
      per_page: 500,
      session: SessionState::default(),
    }
  }
}

/// 迁移前 `defaultSettings.main_font_family` 是 4 段候选字体拼成的 CSS 列表。
/// GPUI 只接受单一字体族，这里收窄到各平台的实际可用字体。
const DEFAULT_MAIN_FONT: &str = if cfg!(target_os = "windows") {
  "Segoe UI"
} else if cfg!(target_os = "macos") {
  "PingFang SC"
} else {
  "Noto Sans CJK SC"
};

impl AppSettings {
  /// 与默认值合并：用于「旧文件缺字段」的场景，保证新字段拿到当前默认值。
  pub fn merged_with_defaults(self) -> Self {
    self
  }
}

/// 设置服务：持有文件路径，负责读写。
#[derive(Debug, Clone)]
pub struct SettingsService {
  path: PathBuf,
}

impl SettingsService {
  /// 默认位置：`<config_dir>/duckling/settings.json`。
  pub fn with_default_path() -> Self {
    let base = dirs::config_dir()
      .or_else(dirs::home_dir)
      .unwrap_or_else(|| PathBuf::from("."));
    Self {
      path: base.join("duckling").join("settings.json"),
    }
  }

  pub fn at(path: impl Into<PathBuf>) -> Self {
    Self { path: path.into() }
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  /// 读设置。文件不存在返回默认值；解析失败也返回默认值，但会留下日志与错误。
  ///
  /// 故意让「解析失败」可被调用方感知：返回 `(settings, Option<错误>)` 太别扭，
  /// 这里改为记录告警并额外提供 [`Self::load_strict`]。
  pub fn load(&self) -> AppSettings {
    match self.load_strict() {
      Ok(settings) => settings,
      Err(ServiceError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
        AppSettings::default()
      }
      Err(err) => {
        log::warn!("读取设置失败，使用默认值（{}）: {err}", self.path.display());
        AppSettings::default()
      }
    }
  }

  /// 严格读：文件缺失即错误。单元测试与「导入配置」用这个。
  pub fn load_strict(&self) -> Result<AppSettings> {
    let text =
      std::fs::read_to_string(&self.path).map_err(|e| ServiceError::io_at(&self.path, e))?;
    let settings: AppSettings = serde_json::from_str(&text)?;
    Ok(settings)
  }

  /// 原子写：先写临时文件再 rename，避免半截文件覆盖掉可用配置。
  pub fn save(&self, settings: &AppSettings) -> Result<()> {
    if let Some(parent) = self.path.parent() {
      std::fs::create_dir_all(parent).map_err(|e| ServiceError::io_at(parent, e))?;
    }

    let json = serde_json::to_string_pretty(settings)?;
    let tmp = self.path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| ServiceError::io_at(&tmp, e))?;

    // Windows 上 rename 到已存在的文件会失败，先删目标。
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
    let dir = std::env::temp_dir().join(format!("duckling-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
  }

  #[test]
  fn defaults_match_tauri_values() {
    let s = AppSettings::default();
    assert_eq!(s.precision, 4);
    assert_eq!(s.per_page, 500);
    assert_eq!(s.table_font_family, "Consolas");
    assert!(s.beautify);
    assert_eq!(s.theme, ThemePreference::System);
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
    // 旧配置文件没有 `session` 字段：等价于「不恢复上次会话」，而不是解析失败。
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
        // 指向被丢弃的 `:memory:`，整条丢。
        SessionTab {
          source: 0,
          target: "ghost".into(),
          ..SessionTab::default()
        },
        // 指向重复项，重映射到第一次出现的下标。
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
