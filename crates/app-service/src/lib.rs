//! `app-service`：把 Tauri 时代的 14 个 `#[tauri::command]` 改造为普通异步方法。
//!
//! 这一层刻意不依赖 `gpui`：
//!
//! - UI 层只通过这里暴露的 DTO 取数据，从而可以做 headless 快照测试；
//! - 这里可以独立写单元测试，不需要窗口、不需要事件循环。
//!
//! 与 Tauri 版的对应关系见 `docs/tauri-to-gpui-migration.md` §5.2。

pub mod db_service;
pub mod dialect;
pub mod error;
pub mod settings;
pub mod sql_format;

pub use db_service::{DbService, OpenedFiles, QueryResult};
pub use dialect::DialectPayload;
pub use error::{Result, ServiceError};
pub use settings::{AppSettings, SettingsService};