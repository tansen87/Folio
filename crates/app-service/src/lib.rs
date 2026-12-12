//! `app-service`: the 14 Tauri `#[tauri::command]`s turned into plain async methods.
//!
//! This layer deliberately does not depend on `gpui`:
//!
//! - the UI reads data only through the DTOs exposed here, so it can be snapshot-tested;
//! - unit tests run without a window or an event loop.
//!
//! See `docs/tauri-to-gpui-migration.md` §5.2 for the mapping to the Tauri version.
//!
//! P2 added the write path (`export` for CSV / Parquet / XLSX, plus `load_csv`)
//! and the completion data the SQL editor needs ([`sql_completion`]).

pub mod db_service;
pub mod dialect;
pub mod error;
pub mod export;
pub mod history;
pub mod i18n;
pub mod settings;
pub mod sql_completion;
pub mod sql_format;
pub mod update;

pub use db_service::{
  CsvLoadReport, DbService, ExportSummary, LoadCsvOptions, OpenedFiles, QueryResult,
};
pub use dialect::DialectPayload;
pub use error::{InputError, Result, ServiceError};
pub use export::{ExportFormat, SEPARATOR_VALUES, normalize_separator};
pub use history::{HISTORY_LIMIT, HistoryEntry, HistoryService};
pub use i18n::{LanguagePreference, Locale, Text};
pub use settings::{AppSettings, SessionState, SessionTab, SessionTabKind, SettingsService};
pub use sql_completion::{
  Columns, CompletionContext, CompletionItem, CompletionKind, SchemaIndex, SqlCompletion,
  SuggestRequest, schema_index,
};
pub use update::{
  DownloadOutcome, DownloadProgress, Downloaded, InstallHandoff, Manifest, ManifestError,
  UpdateInfo, UpdateService, UpdateStatus, current_target, running_version,
};
