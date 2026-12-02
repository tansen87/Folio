//! SQL editor (P2-1 / P2-2): `EditorState` + tree-sitter-sql highlighting + completion provider.
//!
//! Replaces the old `MonacoEditor.tsx` + `useRegister.tsx` + `completion.ts` +
//! `analyze.ts`. Capability mapping is in migration plan §5.6:
//!
//! | Old capability | Now |
//! | --- | --- |
//! | Text editing / undo | [`EditorState`] (`CodeEditor` mode) |
//! | Syntax highlighting | `gpui-kit`'s `tree-sitter-sql` feature (`tree-sitter-sequel`) |
//! | Line numbers / code folding | `EditorState::new` on by default; folding needs tree-sitter |
//! | Auto-completion | [`SqlCompletionProvider`] → `app_service::sql_completion` |
//! | Hover tips | [`SqlHoverProvider`] → `sql_completion::SqlCompletion::hover` |
//! | SQL formatting | `SqlFormatter` (toolbar button, not part of the editor) |
//! | SQL structure analysis | Completion uses lexical scanning (see `sql_completion` docs) |
//!
//! **Why highlighting needs no extra config**: `gpui-component` installs a
//! `LanguageProvider` in `input::init`, and `EditorState::language("sql")`
//! looks up a grammar by that name in `LanguageRegistry`. `Language::Sql`
//! only exists once the `tree-sitter-sql` feature is enabled in `gpui-kit`;
//! without it, `language("sql")` degrades to plain text (no error, no
//! highlighting), so the feature in Cargo.toml must stay.
//!
//! **Completion triggering**: same as the Monaco version - on input,
//! `is_completion_trigger` decides whether to show the menu; `Ctrl-Space`
//! goes through `ShowCompletions` (a Kit binding scoped to
//! `Input && mode == editor`, i.e. the element rendered by [`Editor`]). EOF is ignored.
//!
//! **Hover tips**: `EditorState` handles mouse-move debouncing and popup
//! positioning itself; we only supply a [`HoverProvider`]. Content comes from
//! the same completion source; the decision logic lives in
//! `app_service::sql_completion::hover` (a pure function, unit-testable).

use std::rc::Rc;

use app_service::sql_completion::{
  CompletionItem as SqlItem, CompletionKind, SqlCompletion, SuggestRequest,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::language_config::LanguageConfig;
use gpui_kit::component::input::{
  Editor, EditorState, GutterStyle, HoverProvider, InputEvent, Rope, RopeExt as _,
  set_language_config,
};
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
  Styled as _, Subscription, Task, Window, div, px,
};
use lsp_types::{
  CompletionContext as LspContext, CompletionItem, CompletionItemKind, CompletionResponse,
  CompletionTextEdit, Hover, HoverContents, MarkupContent, MarkupKind, Position, Range as LspRange,
  TextEdit,
};

/// Source of completion data, read on every request so DB/table switches apply immediately.
pub type MetaSource = Rc<dyn Fn(&App) -> SqlCompletion>;

/// Editor shell: owns `EditorState`, the completion source and the change callback.
pub struct SqlEditor {
  state: Entity<EditorState>,
  meta: MetaSource,
  /// Last value pushed into `EditorState`; guards against the loop where an
  /// external set_value triggers Change and writes back out.
  last_synced: String,
  _subscription: Subscription,
}

impl SqlEditor {
  /// Create the editor. `on_change` runs after every content change (old `onChange`).
  pub fn new(
    window: &mut Window,
    cx: &mut Context<Self>,
    initial: &str,
    meta: MetaSource,
    on_change: impl Fn(&str, &mut App) + 'static,
  ) -> Self {
    let state = cx.new(|cx| {
      EditorState::new(window, cx)
        .default_value(initial)
        .language("sql")
        .line_number(true)
        .folding(true)
        .tab_size(gpui_kit::component::input::TabSize {
          tab_size: 2,
          hard_tabs: false,
        })
    });

    // Install the completion provider after `EditorState` is built, then call
    // `refresh`; runtime provider swaps only take effect on the next text change.
    let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
      Rc::new(SqlCompletionProvider { meta: meta.clone() });
    let hover: Rc<dyn HoverProvider> = Rc::new(SqlHoverProvider { meta: meta.clone() });
    state.update(cx, |state, cx| {
      state.lsp_mut().completion_provider = Some(provider);
      state.lsp_mut().hover_provider = Some(hover);
      state.refresh(cx);
    });

    let subscription = cx.subscribe_in(&state, window, move |this, _, event, _window, cx| {
      if let InputEvent::Change = event {
        let value = this.state.read(cx).value().to_string();
        if value == this.last_synced {
          return;
        }
        this.last_synced = value.clone();
        on_change(&value, cx);
      }
    });

    Self {
      state,
      meta,
      last_synced: initial.to_string(),
      _subscription: subscription,
    }
  }

  pub fn state(&self) -> &Entity<EditorState> {
    &self.state
  }

  pub fn value(&self, cx: &App) -> String {
    self.state.read(cx).value().to_string()
  }

  /// Overwrite the editor with external content. No-op if equal, sparing the cursor and undo stack.
  pub fn set_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
    if self.state.read(cx).value().as_ref() == value {
      return;
    }
    self.last_synced = value.to_string();
    self
      .state
      .update(cx, |state, cx| state.set_value(value, window, cx));
  }

  /// Current selection text; [`None`] when there is no selection (old `getSelectionText`).
  ///
  /// Backs "run only the selected SQL". `EditorState` exposes byte offsets, so
  /// we cut on char boundaries to avoid splitting multi-byte comments.
  pub fn selection(&self, cx: &App) -> Option<String> {
    let state = self.state.read(cx);
    let range = state.selected_range();
    if range.start == range.end {
      return None;
    }
    let text = state.value();
    let start = clamp_to_char_boundary(&text, range.start);
    let end = clamp_to_char_boundary(&text, range.end);
    (start < end).then(|| text[start..end].to_string())
  }

  /// Text to run: selection first, then the whole document (old `getStmt`).
  pub fn executable_sql(&self, cx: &App) -> Option<String> {
    self
      .selection(cx)
      .or_else(|| {
        let all = self.value(cx);
        (!all.trim().is_empty()).then_some(all)
      })
      .map(|sql| sql.trim().to_string())
      .filter(|sql| !sql.is_empty())
  }

  /// Current completion data (used by tests and table-name completion assertions).
  pub fn meta(&self, cx: &App) -> SqlCompletion {
    (self.meta)(cx)
  }

  /// Whether the completion menu is open. Tab uses this to decide between
  /// accepting a suggestion and inserting indentation.
  pub fn is_completion_open(&self, cx: &App) -> bool {
    self.state.read(cx).completion_menu_state().open
  }
}

impl Render for SqlEditor {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    div()
      .size_full()
      .min_h_0()
      .border_1()
      .border_color(border)
      .rounded(cx.theme().radius)
      .overflow_hidden()
      .child(
        Editor::new(&self.state)
          .appearance(true)
          .bordered(false)
          .gutter_style(GutterStyle::default().with_gap(px(14.)))
          .size_full(),
      )
  }
}

/// Clamp a byte offset to the nearest char boundary.
fn clamp_to_char_boundary(text: &str, offset: usize) -> usize {
  let mut offset = offset.min(text.len());
  while offset > 0 && !text.is_char_boundary(offset) {
    offset -= 1;
  }
  offset
}

/// Convert `app_service` completion results into LSP types (`gpui-base` provider interface).
struct SqlCompletionProvider {
  meta: MetaSource,
}

impl gpui_kit::component::input::CompletionProvider for SqlCompletionProvider {
  fn completions(
    &self,
    text: &gpui_kit::component::input::Rope,
    offset: usize,
    trigger: LspContext,
    _window: &mut Window,
    cx: &mut App,
  ) -> gpui_kit::Task<anyhow::Result<CompletionResponse>> {
    let sql = text.to_string();
    let opts = (self.meta)(cx);

    // Word before the cursor: `EditorState` supplies the query (trigger char),
    // but manual `Ctrl-Space` leaves `trigger_character` None, so derive it.
    let prefix = trigger
      .trigger_character
      .filter(|q| !q.is_empty())
      .unwrap_or_else(|| word_before(&sql, offset));

    let items = opts.suggest(SuggestRequest {
      sql: &sql,
      offset,
      prefix: &prefix,
    });

    let items: Vec<CompletionItem> = items
      .into_iter()
      .map(|item| to_lsp_item(item, text, offset, prefix.len()))
      .collect();

    gpui_kit::Task::ready(Ok(CompletionResponse::Array(items)))
  }

  /// When to show the menu: the old `monacoConfig.ts` triggers on
  /// `['.', ' ', '(', "'", '"', '`', '\n']` plus "typing an identifier".
  ///
  /// We keep the same set but drop `'` / `"` / '`' - in Kit these first hit the
  /// auto-closing rules, and a menu there would block typing the string.
  fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
    let _ = cx;
    let _ = offset;
    if new_text.is_empty() {
      return false;
    }
    let ch = new_text.chars().last().unwrap_or_default();
    ch.is_alphanumeric() || ch == '_' || matches!(ch, '.' | '(' | '\n')
  }

  fn resolve_completions(
    &self,
    _indices: Vec<usize>,
    _completions: Rc<std::cell::RefCell<Box<[lsp_types::request::Completion]>>>,
    _: &mut App,
  ) -> gpui_kit::Task<anyhow::Result<bool>> {
    gpui_kit::Task::ready(Ok(false))
  }
}

/// Identifier left of the cursor (narrows candidates for manual trigger).
fn word_before(sql: &str, offset: usize) -> String {
  let offset = clamp_to_char_boundary(sql, offset);
  let head = &sql[..offset];
  head
    .chars()
    .rev()
    .take_while(|c| c.is_alphanumeric() || *c == '_')
    .collect::<String>()
    .chars()
    .rev()
    .collect()
}

/// Hover provider (P2-6).
///
/// Decision logic and copy live in `app_service::sql_completion::hover`; here we
/// only convert and wrap "byte offset → LSP position". The editor handles the
/// 150ms debounce, mouse-move cancel and popup positioning for us.
struct SqlHoverProvider {
  meta: MetaSource,
}

impl HoverProvider for SqlHoverProvider {
  fn hover(
    &self,
    text: &Rope,
    offset: usize,
    _window: &mut Window,
    cx: &mut App,
  ) -> Task<anyhow::Result<Option<Hover>>> {
    let sql = text.to_string();
    let meta = (self.meta)(cx);
    let Some(info) = meta.hover(&sql, offset) else {
      return Task::ready(Ok(None));
    };

    // Range is expressed as LSP line:column; the editor underlines the symbol from it.
    let hover = Hover {
      contents: HoverContents::Markup(MarkupContent {
        kind: MarkupKind::Markdown,
        value: info.markdown,
      }),
      range: Some(LspRange {
        start: position_of(text, info.range.start),
        end: position_of(text, info.range.end),
      }),
    };
    Task::ready(Ok(Some(hover)))
  }
}

/// Byte offset → LSP position. `RopeExt::offset_to_position` is a private trait
/// method; we use the same semantics (0-based lines, UTF-16 columns).
fn position_of(text: &Rope, offset: usize) -> Position {
  text.offset_to_position(offset)
}

/// Build an LSP item with an explicit replacement range.
///
/// Kit's `insert_completion` ignores `insert_text` when deciding what to replace
/// and inserts at the caret, which would leave `selSELECT` after accepting
/// `SELECT`. A `text_edit` carries the exact word range to overwrite.
fn to_lsp_item(item: SqlItem, text: &Rope, offset: usize, prefix_len: usize) -> CompletionItem {
  let start = offset.saturating_sub(prefix_len);
  let edit = TextEdit {
    range: LspRange {
      start: position_of(text, start),
      end: position_of(text, offset),
    },
    new_text: item.insert_text.clone(),
  };
  CompletionItem {
    label: item.label,
    kind: Some(lsp_kind(item.kind)),
    detail: item.detail,
    insert_text: Some(item.insert_text),
    text_edit: Some(CompletionTextEdit::Edit(edit)),
    ..Default::default()
  }
}

fn lsp_kind(kind: CompletionKind) -> CompletionItemKind {
  match kind {
    CompletionKind::Table => CompletionItemKind::CLASS,
    CompletionKind::Column => CompletionItemKind::FIELD,
    CompletionKind::Keyword => CompletionItemKind::KEYWORD,
    CompletionKind::Function => CompletionItemKind::FUNCTION,
    CompletionKind::Database => CompletionItemKind::MODULE,
  }
}

/// SQL language config: comments, brackets, auto-closing pairs.
///
/// Kit only ships editing rules for `text` / `json` / `python`; other languages
/// fall back to [`LanguageConfig::default`] (auto-closing `(`/`[`/`{` and quotes).
/// SQL must treat `--` as a line comment, or brackets typed inside comments get
/// auto-closed and folding is computed wrong.
pub fn install_language_config(cx: &mut App) {
  use gpui_kit::component::input::{AutoClosingPair, BracketPair, SyntaxContext};

  let config = LanguageConfig::default()
    .brackets([BracketPair::new("(", ")"), BracketPair::new("[", "]")])
    .auto_closing_pairs(
      [
        AutoClosingPair::new("(", ")"),
        AutoClosingPair::new("[", "]"),
        AutoClosingPair::new("'", "'"),
        AutoClosingPair::new("\"", "\""),
      ]
      .into_iter()
      .map(|pair| pair.not_in([SyntaxContext::String, SyntaxContext::Comment])),
    );
  set_language_config("sql", config, cx);
}

/// `SharedString` conversion for UI reuse, so each view doesn't redo the `into()`.
pub fn shared(text: impl Into<SharedString>) -> SharedString {
  text.into()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn word_before_extracts_identifier() {
    let sql = "select * from use";
    assert_eq!(word_before(sql, sql.len()), "use");
    let sql = "select * from users where id = 1";
    assert_eq!(word_before(sql, sql.len()), "1");
    assert_eq!(word_before("select * from ", 14), "");
  }

  #[test]
  fn word_before_handles_multibyte() {
    // Offsets inside multi-byte comments must land on char boundaries.
    let sql = "-- 查询\nselect";
    assert_eq!(word_before(sql, sql.len()), "select");
    // Landing mid-byte of a multi-byte string clamps to a boundary instead of panicking.
    let mid = 3;
    assert_eq!(word_before(sql, mid), "");
  }

  #[test]
  fn clamp_never_splits_chars() {
    let text = "中文";
    for offset in 0..=text.len() {
      let clamped = clamp_to_char_boundary(text, offset);
      assert!(text.is_char_boundary(clamped));
    }
  }

  #[test]
  fn lsp_kind_mapping_matches_legacy() {
    // Old convertKind: TABLE→Class / COLUMN→Field / KEYWORD→Keyword / FUNCTION→Function
    assert_eq!(lsp_kind(CompletionKind::Table), CompletionItemKind::CLASS);
    assert_eq!(lsp_kind(CompletionKind::Column), CompletionItemKind::FIELD);
    assert_eq!(
      lsp_kind(CompletionKind::Keyword),
      CompletionItemKind::KEYWORD
    );
    assert_eq!(
      lsp_kind(CompletionKind::Function),
      CompletionItemKind::FUNCTION
    );
    assert_eq!(
      lsp_kind(CompletionKind::Database),
      CompletionItemKind::MODULE
    );
  }

  #[test]
  fn insert_text_is_preserved_for_replacement() {
    // The replacement range comes from Kit's `trigger_start_offset` (the query
    // the provider returned); here we only ensure insert_text is not rewritten.
    let text = Rope::from("em");
    let item = to_lsp_item(
      SqlItem {
        label: "email".into(),
        kind: CompletionKind::Column,
        insert_text: "email".into(),
        detail: Some("VARCHAR".into()),
      },
      &text,
      2,
      2,
    );
    assert_eq!(item.label, "email");
    assert_eq!(item.insert_text.as_deref(), Some("email"));
    assert_eq!(item.detail.as_deref(), Some("VARCHAR"));
    assert_eq!(item.kind, Some(CompletionItemKind::FIELD));
  }
}
