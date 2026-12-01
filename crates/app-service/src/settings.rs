//! 设置持久化：JSON 文件替代 `tauri-plugin-store`（§5.1、§8.6）。
//!
//! 迁移前设置存在 WebView 的 `localStorage` / IndexedDB 里，进程外不可读。
//! 现在落到 `dirs::config_dir()/duckling/settings.json`：
//!
//! - 文件缺失 → 用 [`AppSettings::default`] 并**不**立刻写盘，避免只读目录下启动失败；
//! - 文件损坏 → 记日志后回退默认值，不阻塞启动（用户还能从界面里改回来）；
//! - 字段缺省 → `serde(default)` 逐字段兜底，旧版本文件可直接反序列化。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CsvSettings {
  pub delimiter: Option<String>,
  pub quote: Option<String>,
  pub escape: Option<String>,
  pub new_line: Option<String>,
}

impl Default for CsvSettings {
  fn default() -> Self {
    Self {
      delimiter: None,
      quote: None,
      escape: None,
      new_line: None,
    }
  }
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
    let text = std::fs::read_to_string(&self.path).map_err(|e| ServiceError::io_at(&self.path, e))?;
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
    let mut settings = AppSettings::default();
    settings.precision = 2;
    settings.theme = ThemePreference::Dark;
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
  }

  #[test]
  fn corrupt_file_does_not_panic() {
    let path = temp_path("corrupt.json");
    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(SettingsService::at(&path).load(), AppSettings::default());
  }
}