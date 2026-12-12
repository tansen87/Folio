//! FOLIO GPUI view layer entry point (P1).
//!
//! The §4.2 directory plan lands here:
//!
//! ```text
//! app-ui/src
//! ├── lib.rs             init(cx): Kit init + theme install + key bindings
//! ├── app.rs             root view: ASide + Sidebar + Content + StatusBar
//! ├── state.rs           AppState / DbList / TabManager
//! ├── theme.rs           light/dark theme (colours come from the old globals.css)
//! ├── format.rs          cell formatting (decimal / date / float precision)
//! ├── table_data.rs      RecordBatch + paging/sort bookkeeping
//! ├── tree_data.rs       database tree model (with search filtering)
//! ├── components/        data_grid (TableDelegate) · sql_editor (P2)
//! ├── dialogs/           load_csv (P2-5; the export dialog lives in table_view)
//! ├── views/             database_tree / table_view / query_view (P2)
//! ```
//!
//! **Layering** (§4.1): this crate only consumes DTOs from `app-service` and never calls
//! `datasource`; `app-service` in turn does not depend on `gpui`. Both sides test independently.

pub mod app;
pub mod components;
pub mod dialogs;
pub mod failure;
pub mod format;
pub mod state;
pub mod table_data;
pub mod theme;
pub mod tree_data;
pub mod update_panel;
pub mod views;

use gpui_kit::{App, KeyBinding};

gpui_kit::actions!(
  folio,
  [
    /// Open a file.
    OpenFile,
    /// Open a folder.
    OpenFolder,
    /// Switch the theme.
    ToggleTheme,
    /// Refresh the current table.
    RefreshTable,
    /// Open a new query tab on the current source.
    NewQuery,
    /// Close the active tab.
    CloseTab,
    /// Run the SQL of the query tab (Ctrl-Enter).
    RunQuery,
    /// Format the SQL of the query tab.
    FormatSql,
    /// Accept the selected completion in the SQL editor (Tab).
    ///
    /// Bound globally so it outranks Kit's `IndentInline`; the handler forwards
    /// it to the editor only while its completion menu is open, and propagates
    /// otherwise so Tab keeps inserting spaces.
    AcceptCompletion,
    /// Copy the grid selection (Ctrl-C).
    ///
    /// Scoped to Kit's `DataTable` key context, not global: the SQL editor has its own
    /// Ctrl-C for text, and a global binding would outrank it (see the `Ctrl-Enter` note
    /// in `AGENTS.md` §5). The grid takes focus on a cell press, so the context is active
    /// exactly while the user is working in the table.
    CopyGridSelection,
    /// Close the topmost transient surface: the history preview or the clear confirmation.
    ///
    /// Bound globally, but handled only while one of those is open (the root attaches the
    /// handler conditionally), so a closed preview never takes Escape away from the search box.
    DismissOverlay,
  ]
);

/// Initialise the UI layer. Must run after `gpui_kit::init(cx)` and before the window opens.
pub fn init(cx: &mut App) {
  gpui_kit::init(cx);
  theme::install(cx);

  // SQL editing rules (`--` comments, bracket pairs) are registered once here and match
  // `EditorState::language("sql")`. Without them the editor still works, but typing a
  // bracket inside a comment gets auto-closed.
  components::sql_editor::install_language_config(cx);

  cx.bind_keys([
    KeyBinding::new("ctrl-o", OpenFile, None),
    KeyBinding::new("ctrl-shift-o", OpenFolder, None),
    KeyBinding::new("ctrl-shift-l", ToggleTheme, None),
    KeyBinding::new("ctrl-r", RefreshTable, None),
    KeyBinding::new("ctrl-n", NewQuery, None),
    KeyBinding::new("ctrl-w", CloseTab, None),
    // In the SQL editor Ctrl-Enter runs immediately; Kit binds `Enter` on `Input mode=editor`
    // to a newline, so the two never collide.
    KeyBinding::new("ctrl-enter", RunQuery, None),
    KeyBinding::new("ctrl-shift-f", FormatSql, None),
    KeyBinding::new("tab", AcceptCompletion, None),
    KeyBinding::new("ctrl-c", CopyGridSelection, Some("DataTable")),
    // Handled only while a history surface is open (see `AppRoot::render`); otherwise it stays
    // unhandled and the search box keeps its own Escape.
    KeyBinding::new("escape", DismissOverlay, None),
  ]);
}

pub use app::AppRoot;
pub use state::AppState;
pub use theme::{ThemePreference, apply as apply_theme};
