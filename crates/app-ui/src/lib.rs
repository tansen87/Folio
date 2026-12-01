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
//! ├── components/        data_grid（TableDelegate）
//! └── views/             database_tree / table_view
//! ```
//!
//! **分层约束**（§4.1）：本 crate 只依赖 `app-service` 暴露的 DTO，不直接
//! 调用 `connector`；`app-service` 反过来也不依赖 `gpui`。两侧都能独立测试。

pub mod app;
pub mod components;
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
  ]
);

/// 初始化 UI 层。必须在 `gpui_kit::init(cx)` 之后、打开窗口之前调用。
pub fn init(cx: &mut App) {
  gpui_kit::init(cx);
  theme::install(cx);

  cx.bind_keys([
    KeyBinding::new("ctrl-o", OpenFile, None),
    KeyBinding::new("ctrl-shift-o", OpenFolder, None),
    KeyBinding::new("ctrl-shift-l", ToggleTheme, None),
    KeyBinding::new("ctrl-r", RefreshTable, None),
  ]);
}

pub use app::AppRoot;
pub use state::AppState;
pub use theme::{ThemePreference, apply as apply_theme};