//! DUCKLING GPUI 视图层入口（P1）。
//!
//! 迁移方案的 §4.2 目录规划在这里落地：
//!
//! ```text
//! app-ui/src
//! ├── lib.rs             init(cx)：Kit 初始化 + 主题安装 + 快捷键
//! ├── app.rs             根视图：ASide + Sidebar + Content + StatusBar
//! ├── state.rs           AppState / DbList / TabManager
//! ├── theme.rs           明暗主题（色值来自旧版 globals.css）
//! ├── format.rs          单元格格式化（Decimal / 日期 / 浮点精度）
//! ├── table_data.rs      RecordBatch + 分页/排序簿记
//! ├── tree_data.rs       数据库树数据模型（含搜索过滤）
//! ├── components/        data_grid（TableDelegate）· sql_editor（P2）
//! ├── dialogs/           load_csv（P2-5，导出对话框在 table_view 内）
//! ├── views/             database_tree / table_view / query_view（P2）
//! ```
//!
//! **分层约束**（§4.1）：本 crate 只依赖 `app-service` 暴露的 DTO，不直接
//! 调用 `connector`；`app-service` 反过来也不依赖 `gpui`。两侧都能独立测试。

pub mod app;
pub mod components;
pub mod dialogs;
pub mod format;
pub mod state;
pub mod table_data;
pub mod theme;
pub mod tree_data;
pub mod views;

use gpui_kit::{App, KeyBinding};

gpui_kit::actions!(
  duckling,
  [
    /// 打开文件。
    OpenFile,
    /// 打开文件夹。
    OpenFolder,
    /// 切换主题。
    ToggleTheme,
    /// 刷新当前表格。
    RefreshTable,
    /// 在当前数据源上新建查询标签。
    NewQuery,
    /// 关闭当前标签页。
    CloseTab,
    /// 执行查询标签里的 SQL（Ctrl-Enter）。
    RunQuery,
    /// 格式化查询标签里的 SQL。
    FormatSql,
  ]
);

/// 初始化 UI 层。必须在 `gpui_kit::init(cx)` 之后、打开窗口之前调用。
pub fn init(cx: &mut App) {
  gpui_kit::init(cx);
  theme::install(cx);

  // SQL 的编辑规则（`--` 注释、SQL 括号）在 `init` 里注册一次即可，
  // 与 `EditorState::language("sql")` 对应；漏掉它编辑器仍可用，只是注释里
  // 输入括号会被自动闭合。
  components::sql_editor::install_language_config(cx);

  cx.bind_keys([
    KeyBinding::new("ctrl-o", OpenFile, None),
    KeyBinding::new("ctrl-shift-o", OpenFolder, None),
    KeyBinding::new("ctrl-shift-l", ToggleTheme, None),
    KeyBinding::new("ctrl-r", RefreshTable, None),
    KeyBinding::new("ctrl-n", NewQuery, None),
    KeyBinding::new("ctrl-w", CloseTab, None),
    // SQL 编辑器里 Ctrl-Enter 直接执行；Kit 的 `Enter` 绑定在
    // `Input mode=editor` 上是换行，两者不冲突。
    KeyBinding::new("ctrl-enter", RunQuery, None),
    KeyBinding::new("ctrl-shift-f", FormatSql, None),
  ]);
}

pub use app::AppRoot;
pub use state::AppState;
pub use theme::{ThemePreference, apply as apply_theme};
