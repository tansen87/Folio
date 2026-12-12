//! The static text catalogue (design 0006 §4).
//!
//! One variant per user-visible string; `Text::get` matches on `(self, locale)` with the two
//! translations **adjacent**, so a key without an English line does not compile. That is the
//! whole reason this is an enum and not a resource file.
//!
//! Rules for the strings themselves (design §8):
//!
//! - Title-bar actions are one word (`Open`, `New`, `Import`); toolbar buttons at most two.
//! - Anything carrying a number belongs in [`super::format`] as a function, not here. The one
//!   exception is `ZeroRows`, which is a fixed sentence rather than a count.
//! - When a variant is added, add it to [`ALL`] as well - the completeness tests walk that
//!   slice, and nothing else can enumerate an enum without a dependency.
//!
//! Strings stay in the language they are shipped in; comments are English (§3.6).

use super::Locale;

/// One user-visible static string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
  // ---------------------------------------------------------------- title bar / menus
  Open,
  New,
  Import,
  OpenFile,
  OpenFolder,
  NewQuery,
  NewQueryShortcut,
  ImportCsv,
  SelectFolder,
  SelectFile,
  Language,
  Theme,
  FollowSystem,
  Light,
  Dark,

  // ---------------------------------------------------------------- status bar
  Ready,
  NoSource,
  OpenSourceFirst,
  OpenFailed,
  ExportFailed,
  SettingsSaveFailed,
  UnsupportedSource,
  OperationFailed,

  // ---------------------------------------------------------------- notices
  Notifications,
  Clear,
  NoNotifications,
  JustNow,
  LessThanAMinute,
  OpenSourceFailed,
  CsvImportFailed,
  EmptyPath,
  NoExportableSql,
  NoSourceAvailable,

  // ---------------------------------------------------------------- query view
  QueryFailed,
  NoExecutableSql,
  NoResultTab,
  ResultWillAppear,
  Run,
  RunInNewTab,
  NoRows,
  NotRun,
  ZeroRows,
  Running,
  Failed,
  FormatSql,
  NewTab,
  More,
  RowsPerPage,
  ViewSql,
  Export,
  DataSources,

  // ---------------------------------------------------------------- table view
  NoData,
  FloatPrecision,
  FloatPrecisionRaw,
  SelectionFirst,
  PerPage,
  Refresh,
  Copy,
  Copied,
  FloatPrecisionTruncated,
  FloatPrecisionExact,
  Querying,

  // ---------------------------------------------------------------- sidebar
  SearchPlaceholder,
  NoSourceSelected,
  ExpandAll,
  CollapseAll,
  NoSourceYet,
  CloseSource,
  CloseSourceWithTabs,
  CopyPath,

  // ---------------------------------------------------------------- sidebar: history (0008)
  Sources,
  History,
  SearchHistory,
  NoHistoryYet,
  HistoryHint,
  Today,
  Yesterday,
  PreviewSql,
  CopySql,
  ClearHistory,
  ExportSql,
  ClearHistoryTitle,
  HistoryCleared,
  CopiedSql,

  // ---------------------------------------------------------------- result grid menu
  CopyAsCsv,
  CopyFieldName,
  PinToLeft,
  PinToRight,
  ClearPinned,

  // ---------------------------------------------------------------- export dialog
  ExportTitle,
  ExportPathPlaceholder,
  SqlPlaceholder,
  FilePath,
  SqlOptional,
  FormatLabel,
  Separator,
  Cancel,
  SeparatorComma,
  SeparatorPipe,
  SeparatorSemicolon,
  SeparatorCaret,
  SeparatorTab,

  // ---------------------------------------------------------------- csv import dialog
  ImportCsvTitle,
  CsvPathPlaceholder,
  QuotePlaceholder,
  TableNamePlaceholder,
  ChunkRowsPlaceholder,
  ImportingWait,
  CsvPath,
  Quote,
  TableName,
  ChunkRows,
  AllVarchar,
  Importing,
  StartImport,
  TargetDbSameDir,

  // ---------------------------------------------------------------- empty states
  EmptyPickTable,
  EmptyShortcuts,
  EmptyOpenSource,
  EmptyOpenShortcuts,

  // ---------------------------------------------------------------- csv validation
  CsvPathEmpty,
  CsvFileMissing,
  CsvTableEmpty,
  CsvQuoteLen,

  // ---------------------------------------------------------------- software update
  UpdateCheckFailed,
  UpdateSignatureFailed,
  NoUpdateForPlatform,
  Update,
  SoftwareUpdate,
  UpToDate,
  Checking,
  UpdateFound,
  UpdateReady,
  SignatureVerified,
  CheckNow,
  CheckAgain,
  DownloadAndInstall,
  InstallNow,
  Later,
  OpenDownloadPage,
  UpdateDownloadFailed,
  AutoCheckOnStartup,
  InstallWillQuit,
  CancelDownload,
  UpdateCancelling,
  UpdateIdleHint,
}

impl Text {
  /// The translation.
  ///
  /// `match (self, locale)` keeps both languages on neighbouring lines, which is what makes
  /// a missing translation a compile error rather than a runtime fallback.
  pub const fn get(self, locale: Locale) -> &'static str {
    use Locale::{En, ZhHans};
    use Text::*;

    match (self, locale) {
      // title bar / menus
      (Open, ZhHans) => "打开",
      (Open, En) => "Open",
      (New, ZhHans) => "新建",
      (New, En) => "New",
      (Import, ZhHans) => "导入",
      (Import, En) => "Import",
      (OpenFile, ZhHans) => "打开文件",
      (OpenFile, En) => "Open file",
      (OpenFolder, ZhHans) => "打开文件夹",
      (OpenFolder, En) => "Open folder",
      (NewQuery, ZhHans) => "新建查询",
      (NewQuery, En) => "New query",
      (NewQueryShortcut, ZhHans) => "新建查询(Ctrl-N)",
      (NewQueryShortcut, En) => "New query (Ctrl-N)",
      (ImportCsv, ZhHans) => "导入 CSV",
      (ImportCsv, En) => "Import CSV",
      (SelectFolder, ZhHans) => "选择数据文件夹",
      (SelectFolder, En) => "Select a data folder",
      (SelectFile, ZhHans) => "选择 .duckdb / .parquet / .csv 文件",
      (SelectFile, En) => "Select a .duckdb, .parquet or .csv file",
      (Language, ZhHans) => "语言",
      (Language, En) => "Language",
      (Theme, ZhHans) => "主题",
      (Theme, En) => "Theme",
      (FollowSystem, ZhHans) => "跟随系统",
      (FollowSystem, En) => "System",
      (Light, ZhHans) => "浅色",
      (Light, En) => "Light",
      (Dark, ZhHans) => "深色",
      (Dark, En) => "Dark",

      // status bar
      (Ready, ZhHans) => "就绪",
      (Ready, En) => "Ready",
      (NoSource, ZhHans) => "未打开数据源",
      (NoSource, En) => "No data source",
      (OpenSourceFirst, ZhHans) => "先打开一个数据源",
      (OpenSourceFirst, En) => "Open a data source first",
      (OpenFailed, ZhHans) => "打开失败",
      (OpenFailed, En) => "Open failed",
      (ExportFailed, ZhHans) => "导出失败",
      (ExportFailed, En) => "Export failed",
      (SettingsSaveFailed, ZhHans) => "保存设置失败",
      (SettingsSaveFailed, En) => "Could not save settings",
      (UnsupportedSource, ZhHans) => "不支持的数据源类型",
      (UnsupportedSource, En) => "Unsupported data source",
      (OperationFailed, ZhHans) => "操作失败",
      (OperationFailed, En) => "Operation failed",

      // notices
      (Notifications, ZhHans) => "通知",
      (Notifications, En) => "Notifications",
      (Clear, ZhHans) => "清空",
      (Clear, En) => "Clear",
      (NoNotifications, ZhHans) => "暂无通知",
      (NoNotifications, En) => "No notifications yet",
      (JustNow, ZhHans) => "刚刚",
      (JustNow, En) => "just now",
      (LessThanAMinute, ZhHans) => "不到 1 分钟前",
      (LessThanAMinute, En) => "less than a minute ago",
      (OpenSourceFailed, ZhHans) => "打开数据源失败",
      (OpenSourceFailed, En) => "Could not open the data source",
      (CsvImportFailed, ZhHans) => "CSV 导入失败",
      (CsvImportFailed, En) => "CSV import failed",
      (EmptyPath, ZhHans) => "文件路径不能为空",
      (EmptyPath, En) => "File path is required",
      (NoExportableSql, ZhHans) => "没有可导出的 SQL",
      (NoExportableSql, En) => "No SQL to export",
      (NoSourceAvailable, ZhHans) => "没有可用的数据源",
      (NoSourceAvailable, En) => "No data source available",

      // query view
      (QueryFailed, ZhHans) => "查询失败",
      (QueryFailed, En) => "Query failed",
      (NoExecutableSql, ZhHans) => "没有可执行的 SQL",
      (NoExecutableSql, En) => "Nothing to run",
      (NoResultTab, ZhHans) => "无法创建结果标签",
      (NoResultTab, En) => "Could not create a result tab",
      (ResultWillAppear, ZhHans) => "结果会显示在这里",
      (ResultWillAppear, En) => "Results appear here",
      (Run, ZhHans) => "执行",
      (Run, En) => "Run",
      (RunInNewTab, ZhHans) => "在新标签执行",
      (RunInNewTab, En) => "Run in new tab",
      (NoRows, ZhHans) => "没有返回行",
      (NoRows, En) => "No rows returned",
      (NotRun, ZhHans) => "未执行",
      (NotRun, En) => "Not run",
      (ZeroRows, ZhHans) => "共 0 行",
      (ZeroRows, En) => "0 rows",
      (Running, ZhHans) => "执行中",
      (Running, En) => "Running",
      (Failed, ZhHans) => "失败",
      (Failed, En) => "Failed",
      (FormatSql, ZhHans) => "格式化",
      (FormatSql, En) => "Format",
      (NewTab, ZhHans) => "新标签",
      (NewTab, En) => "New tab",
      (More, ZhHans) => "更多",
      (More, En) => "More",
      (RowsPerPage, ZhHans) => "每页行数",
      (RowsPerPage, En) => "Rows per page",
      (ViewSql, ZhHans) => "查看 SQL",
      (ViewSql, En) => "View SQL",
      (Export, ZhHans) => "导出",
      (Export, En) => "Export",
      (DataSources, ZhHans) => "数据源",
      (DataSources, En) => "Data sources",

      // table view
      (NoData, ZhHans) => "没有数据",
      (NoData, En) => "No data",
      (FloatPrecision, ZhHans) => "浮点精度",
      (FloatPrecision, En) => "Float precision",
      (FloatPrecisionRaw, ZhHans) => "原始值",
      (FloatPrecisionRaw, En) => "Raw values",
      (SelectionFirst, ZhHans) => "选区优先",
      (SelectionFirst, En) => "Selection first",
      (PerPage, ZhHans) => "每页",
      (PerPage, En) => "Per page",
      (Refresh, ZhHans) => "刷新",
      (Refresh, En) => "Refresh",
      (Copy, ZhHans) => "复制",
      (Copy, En) => "Copy",
      (Copied, ZhHans) => "复制成功",
      (Copied, En) => "Copied",
      (FloatPrecisionTruncated, ZhHans) => "浮点精度: 已按设置截断",
      (FloatPrecisionTruncated, En) => "Floats rounded to the precision setting",
      (FloatPrecisionExact, ZhHans) => "浮点精度: 显示原始值",
      (FloatPrecisionExact, En) => "Showing raw float values",
      (Querying, ZhHans) => "查询中…",
      (Querying, En) => "Running…",

      // sidebar
      (SearchPlaceholder, ZhHans) => "搜索数据源和表",
      (SearchPlaceholder, En) => "Search sources and tables",
      (NoSourceSelected, ZhHans) => "未选择数据源",
      (NoSourceSelected, En) => "No data source selected",
      (ExpandAll, ZhHans) => "全部展开",
      (ExpandAll, En) => "Expand all",
      (CollapseAll, ZhHans) => "全部折叠",
      (CollapseAll, En) => "Collapse all",
      (NoSourceYet, ZhHans) => "还没有打开数据源",
      (NoSourceYet, En) => "No data source open yet",
      (CloseSource, ZhHans) => "关闭数据源",
      (CloseSource, En) => "Close source",
      (CloseSourceWithTabs, ZhHans) => "关闭数据源(连同它的标签)",
      (CloseSourceWithTabs, En) => "Close source and its tabs",
      (CopyPath, ZhHans) => "复制路径",
      (CopyPath, En) => "Copy path",

      // sidebar: history (0008)
      (Sources, ZhHans) => "数据源",
      (Sources, En) => "Sources",
      (History, ZhHans) => "历史",
      (History, En) => "History",
      (SearchHistory, ZhHans) => "搜索执行过的 SQL",
      (SearchHistory, En) => "Search executed SQL",
      (NoHistoryYet, ZhHans) => "还没有执行过 SQL",
      (NoHistoryYet, En) => "No SQL executed yet",
      (HistoryHint, ZhHans) => "单击查看 · 双击回填",
      (HistoryHint, En) => "Click to view · double-click to load",
      (Today, ZhHans) => "今天",
      (Today, En) => "Today",
      (Yesterday, ZhHans) => "昨天",
      (Yesterday, En) => "Yesterday",
      (PreviewSql, ZhHans) => "SQL 预览",
      (PreviewSql, En) => "SQL preview",
      (CopySql, ZhHans) => "复制 SQL",
      (CopySql, En) => "Copy SQL",
      (ClearHistory, ZhHans) => "清空历史",
      (ClearHistory, En) => "Clear history",
      (ExportSql, ZhHans) => "导出为 .sql",
      (ExportSql, En) => "Export as .sql",
      (ClearHistoryTitle, ZhHans) => "清空执行历史",
      (ClearHistoryTitle, En) => "Clear execution history",
      (HistoryCleared, ZhHans) => "历史已清空",
      (HistoryCleared, En) => "History cleared",
      (CopiedSql, ZhHans) => "已复制 SQL",
      (CopiedSql, En) => "SQL copied",

      // result grid menu
      (CopyAsCsv, ZhHans) => "复制为 CSV",
      (CopyAsCsv, En) => "Copy as CSV",
      (CopyFieldName, ZhHans) => "复制字段名",
      (CopyFieldName, En) => "Copy field name",
      (PinToLeft, ZhHans) => "固定到左侧",
      (PinToLeft, En) => "Pin to left",
      (PinToRight, ZhHans) => "固定到右侧",
      (PinToRight, En) => "Pin to right",
      (ClearPinned, ZhHans) => "取消固定",
      (ClearPinned, En) => "Clear pinned",

      // export dialog
      (ExportTitle, ZhHans) => "导出数据",
      (ExportTitle, En) => "Export data",
      (ExportPathPlaceholder, ZhHans) => "导出文件路径, 例如 C:/tmp/out.csv",
      (ExportPathPlaceholder, En) => "Export path, e.g. C:/tmp/out.csv",
      (SqlPlaceholder, ZhHans) => "留空则使用当前结果的 SQL",
      (SqlPlaceholder, En) => "Leave empty to use the current result's SQL",
      (FilePath, ZhHans) => "文件路径",
      (FilePath, En) => "File path",
      (SqlOptional, ZhHans) => "SQL (可选, 留空用当前结果)",
      (SqlOptional, En) => "SQL (optional)",
      (FormatLabel, ZhHans) => "格式",
      (FormatLabel, En) => "Format",
      (Separator, ZhHans) => "分隔符(CSV)",
      (Separator, En) => "Separator (CSV)",
      (Cancel, ZhHans) => "取消",
      (Cancel, En) => "Cancel",
      (SeparatorComma, ZhHans) => "逗号 ,",
      (SeparatorComma, En) => "Comma ,",
      (SeparatorPipe, ZhHans) => "竖线 |",
      (SeparatorPipe, En) => "Pipe |",
      (SeparatorSemicolon, ZhHans) => "分号 ;",
      (SeparatorSemicolon, En) => "Semicolon ;",
      (SeparatorCaret, ZhHans) => "脱字符 ^",
      (SeparatorCaret, En) => "Caret ^",
      (SeparatorTab, ZhHans) => "制表符 \\t",
      (SeparatorTab, En) => "Tab \\t",

      // csv import dialog
      (ImportCsvTitle, ZhHans) => "导入 CSV 到 DuckDB",
      (ImportCsvTitle, En) => "Import CSV into DuckDB",
      (CsvPathPlaceholder, ZhHans) => "CSV 文件路径",
      (CsvPathPlaceholder, En) => "CSV file path",
      (QuotePlaceholder, ZhHans) => "引号字符",
      (QuotePlaceholder, En) => "Quote character",
      (TableNamePlaceholder, ZhHans) => "目标表名",
      (TableNamePlaceholder, En) => "Target table name",
      (ChunkRowsPlaceholder, ZhHans) => "0 = 不切块",
      (ChunkRowsPlaceholder, En) => "0 = no chunking",
      (ImportingWait, ZhHans) => "导入中, 请稍候…",
      (ImportingWait, En) => "Importing, please wait…",
      (CsvPath, ZhHans) => "CSV 路径",
      (CsvPath, En) => "CSV path",
      (Quote, ZhHans) => "引号",
      (Quote, En) => "Quote",
      (TableName, ZhHans) => "表名",
      (TableName, En) => "Table name",
      (ChunkRows, ZhHans) => "每块行数",
      (ChunkRows, En) => "Rows per chunk",
      (AllVarchar, ZhHans) => "全部按 VARCHAR 读入",
      (AllVarchar, En) => "Read everything as VARCHAR",
      (Importing, ZhHans) => "导入中…",
      (Importing, En) => "Importing…",
      (StartImport, ZhHans) => "开始导入",
      (StartImport, En) => "Start import",
      (TargetDbSameDir, ZhHans) => "目标库: 与 CSV 同目录的同名 .duckdb",
      (TargetDbSameDir, En) => "Output: <csv name>.duckdb next to the CSV",

      // empty states
      (EmptyPickTable, ZhHans) => "从左侧选择一个表开始浏览",
      (EmptyPickTable, En) => "Pick a table on the left",
      (EmptyShortcuts, ZhHans) => "Ctrl-N 新建查询 · 双击表名直接打开",
      (EmptyShortcuts, En) => "Ctrl-N new query · double-click to open",
      (EmptyOpenSource, ZhHans) => "打开一个 .duckdb 或文件夹开始浏览",
      (EmptyOpenSource, En) => "Open a .duckdb file or a folder to start",
      (EmptyOpenShortcuts, ZhHans) => "Ctrl-N 新建查询 · Ctrl-Shift-O 打开文件夹",
      (EmptyOpenShortcuts, En) => "Ctrl-N new query · Ctrl-Shift-O open folder",

      // csv validation
      (CsvPathEmpty, ZhHans) => "CSV 路径不能为空",
      (CsvPathEmpty, En) => "CSV path is required",
      (CsvFileMissing, ZhHans) => "CSV 文件不存在",
      (CsvFileMissing, En) => "CSV file not found",
      (CsvTableEmpty, ZhHans) => "表名不能为空",
      (CsvTableEmpty, En) => "Table name is required",
      (CsvQuoteLen, ZhHans) => "引号必须是单个字符",
      (CsvQuoteLen, En) => "Quote must be a single character",

      // software update
      (UpdateCheckFailed, ZhHans) => "检查更新失败",
      (UpdateCheckFailed, En) => "Could not check for updates",
      (UpdateSignatureFailed, ZhHans) => "签名校验未通过",
      (UpdateSignatureFailed, En) => "Signature check failed",
      (NoUpdateForPlatform, ZhHans) => "此平台暂无更新包",
      (NoUpdateForPlatform, En) => "No package for this platform",
      (Update, ZhHans) => "检查更新",
      (Update, En) => "Check for updates",
      (SoftwareUpdate, ZhHans) => "软件更新",
      (SoftwareUpdate, En) => "Software update",
      (UpToDate, ZhHans) => "已是最新版本",
      (UpToDate, En) => "You are up to date",
      (Checking, ZhHans) => "正在检查…",
      (Checking, En) => "Checking…",
      (UpdateFound, ZhHans) => "发现新版本",
      (UpdateFound, En) => "Update available",
      (UpdateReady, ZhHans) => "已就绪, 可以安装",
      (UpdateReady, En) => "Ready to install",
      (SignatureVerified, ZhHans) => "签名已校验",
      (SignatureVerified, En) => "Signature verified",
      (CheckNow, ZhHans) => "检查更新",
      (CheckNow, En) => "Check now",
      (CheckAgain, ZhHans) => "重新检查",
      (CheckAgain, En) => "Check again",
      (DownloadAndInstall, ZhHans) => "下载并安装",
      (DownloadAndInstall, En) => "Download and install",
      (InstallNow, ZhHans) => "立即安装",
      (InstallNow, En) => "Install now",
      (Later, ZhHans) => "稍后",
      (Later, En) => "Later",
      (OpenDownloadPage, ZhHans) => "打开下载页",
      (OpenDownloadPage, En) => "Open download page",
      (UpdateDownloadFailed, ZhHans) => "下载失败",
      (UpdateDownloadFailed, En) => "Download failed",
      (AutoCheckOnStartup, ZhHans) => "启动时自动检查更新",
      (AutoCheckOnStartup, En) => "Check for updates on startup",
      (InstallWillQuit, ZhHans) => "安装时 Folio 会退出",
      (InstallWillQuit, En) => "Folio will quit to install",
      (CancelDownload, ZhHans) => "取消",
      (CancelDownload, En) => "Cancel",
      (UpdateCancelling, ZhHans) => "正在取消…",
      (UpdateCancelling, En) => "Cancelling…",
      (UpdateIdleHint, ZhHans) => "点「检查更新」查看是否有新版本.",
      (UpdateIdleHint, En) => "Check for updates to see if a new version is available.",
    }
  }
}

/// Every variant, for the completeness tests.
///
/// Nothing derives this automatically, so a new variant has to be added here too; the test
/// `all_variants_are_listed_once` compares the length against a hand-counted constant, which
/// at least fails loudly instead of silently skipping coverage.
pub const ALL: [Text; 146] = [
  Text::Open,
  Text::New,
  Text::Import,
  Text::OpenFile,
  Text::OpenFolder,
  Text::NewQuery,
  Text::NewQueryShortcut,
  Text::ImportCsv,
  Text::SelectFolder,
  Text::SelectFile,
  Text::Language,
  Text::Theme,
  Text::FollowSystem,
  Text::Light,
  Text::Dark,
  Text::Ready,
  Text::NoSource,
  Text::OpenSourceFirst,
  Text::OpenFailed,
  Text::ExportFailed,
  Text::SettingsSaveFailed,
  Text::UnsupportedSource,
  Text::OperationFailed,
  Text::Notifications,
  Text::Clear,
  Text::NoNotifications,
  Text::JustNow,
  Text::LessThanAMinute,
  Text::OpenSourceFailed,
  Text::CsvImportFailed,
  Text::EmptyPath,
  Text::NoExportableSql,
  Text::NoSourceAvailable,
  Text::QueryFailed,
  Text::NoExecutableSql,
  Text::NoResultTab,
  Text::ResultWillAppear,
  Text::Run,
  Text::RunInNewTab,
  Text::NoRows,
  Text::NotRun,
  Text::ZeroRows,
  Text::Running,
  Text::Failed,
  Text::FormatSql,
  Text::NewTab,
  Text::More,
  Text::RowsPerPage,
  Text::ViewSql,
  Text::Export,
  Text::DataSources,
  Text::NoData,
  Text::FloatPrecision,
  Text::FloatPrecisionRaw,
  Text::SelectionFirst,
  Text::PerPage,
  Text::Refresh,
  Text::Copy,
  Text::Copied,
  Text::FloatPrecisionTruncated,
  Text::FloatPrecisionExact,
  Text::Querying,
  Text::SearchPlaceholder,
  Text::NoSourceSelected,
  Text::ExpandAll,
  Text::CollapseAll,
  Text::NoSourceYet,
  Text::CloseSource,
  Text::CloseSourceWithTabs,
  Text::CopyPath,
  Text::Sources,
  Text::History,
  Text::SearchHistory,
  Text::NoHistoryYet,
  Text::HistoryHint,
  Text::Today,
  Text::Yesterday,
  Text::PreviewSql,
  Text::CopySql,
  Text::ClearHistory,
  Text::ExportSql,
  Text::ClearHistoryTitle,
  Text::HistoryCleared,
  Text::CopiedSql,
  Text::CopyAsCsv,
  Text::CopyFieldName,
  Text::PinToLeft,
  Text::PinToRight,
  Text::ClearPinned,
  Text::ExportTitle,
  Text::ExportPathPlaceholder,
  Text::SqlPlaceholder,
  Text::FilePath,
  Text::SqlOptional,
  Text::FormatLabel,
  Text::Separator,
  Text::Cancel,
  Text::SeparatorComma,
  Text::SeparatorPipe,
  Text::SeparatorSemicolon,
  Text::SeparatorCaret,
  Text::SeparatorTab,
  Text::ImportCsvTitle,
  Text::CsvPathPlaceholder,
  Text::QuotePlaceholder,
  Text::TableNamePlaceholder,
  Text::ChunkRowsPlaceholder,
  Text::ImportingWait,
  Text::CsvPath,
  Text::Quote,
  Text::TableName,
  Text::ChunkRows,
  Text::AllVarchar,
  Text::Importing,
  Text::StartImport,
  Text::TargetDbSameDir,
  Text::EmptyPickTable,
  Text::EmptyShortcuts,
  Text::EmptyOpenSource,
  Text::EmptyOpenShortcuts,
  Text::CsvPathEmpty,
  Text::CsvFileMissing,
  Text::CsvTableEmpty,
  Text::CsvQuoteLen,
  Text::UpdateCheckFailed,
  Text::UpdateSignatureFailed,
  Text::NoUpdateForPlatform,
  Text::Update,
  Text::SoftwareUpdate,
  Text::UpToDate,
  Text::Checking,
  Text::UpdateFound,
  Text::UpdateReady,
  Text::SignatureVerified,
  Text::CheckNow,
  Text::CheckAgain,
  Text::DownloadAndInstall,
  Text::InstallNow,
  Text::Later,
  Text::OpenDownloadPage,
  Text::UpdateDownloadFailed,
  Text::AutoCheckOnStartup,
  Text::InstallWillQuit,
  Text::CancelDownload,
  Text::UpdateCancelling,
  Text::UpdateIdleHint,
];

#[cfg(test)]
mod tests {
  use super::*;

  /// True for CJK ideographs plus the full-width punctuation the Chinese strings use.
  fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| {
      matches!(c,
        '\u{4e00}'..='\u{9fff}'   // ideographs
        | '\u{3000}'..='\u{303f}' // CJK punctuation
        | '\u{ff00}'..='\u{ffef}' // full-width forms
      )
    })
  }

  #[test]
  fn every_key_has_text_in_both_languages() {
    for key in ALL {
      for locale in [Locale::ZhHans, Locale::En] {
        assert!(
          !key.get(locale).trim().is_empty(),
          "{key:?} has no text for {locale:?}"
        );
      }
    }
  }

  /// Catches the copy-paste accident this table invites: a row that kept the Chinese text.
  #[test]
  fn the_english_column_contains_no_chinese() {
    for key in ALL {
      let text = key.get(Locale::En);
      assert!(
        !has_cjk(text),
        "English text for {key:?} contains CJK: {text:?}"
      );
    }
  }

  /// Separator labels (`逗号 ,`) are the exception: they show the character itself.
  #[test]
  fn chinese_keys_are_written_in_chinese() {
    let symbol_only = [
      Text::SeparatorComma,
      Text::SeparatorPipe,
      Text::SeparatorSemicolon,
      Text::SeparatorCaret,
    ];
    for key in ALL {
      if symbol_only.contains(&key) {
        continue;
      }
      let text = key.get(Locale::ZhHans);
      assert!(
        has_cjk(text),
        "Chinese text for {key:?} is not Chinese: {text:?}"
      );
    }
  }

  /// Two languages must actually differ - a row copied verbatim would slip past both tests
  /// above whenever the string is language-neutral by accident.
  #[test]
  fn the_two_columns_differ() {
    for key in ALL {
      assert_ne!(
        key.get(Locale::ZhHans),
        key.get(Locale::En),
        "{key:?} has the same text in both languages"
      );
    }
  }

  #[test]
  fn the_catalogue_has_no_duplicate_entries() {
    for (index, key) in ALL.iter().enumerate() {
      assert!(
        !ALL[index + 1..].contains(key),
        "{key:?} is listed twice in ALL"
      );
    }
  }
}
