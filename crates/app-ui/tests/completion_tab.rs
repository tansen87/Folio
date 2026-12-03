//! Tab accepts a SQL completion instead of inserting two spaces.
//!
//! Kit's completion menu only listens for Enter; `Tab` is bound to
//! `IndentInline` inside `Input`. `app_ui::init` binds Tab globally to
//! `AcceptCompletion` (deeper context), so the `QueryView` handler runs first:
//! it forwards Enter only when the menu is open and propagates otherwise.

use app_service::dialect::DialectPayload;
use app_ui::state::AppState;
use app_ui::views::query_view::QueryView;
use gpui_kit::{
  AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
  VisualTestContext, Window, div,
};

struct Harness {
  view: Entity<QueryView>,
}

impl Render for Harness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(self.view.clone())
  }
}

fn setup<'a>(
  cx: &'a mut gpui_kit::TestAppContext,
  initial: &str,
) -> (Entity<QueryView>, &'a mut VisualTestContext) {
  cx.update(app_ui::init);

  let (root, cx) = cx.add_window_view(|window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let tab_id = app.update(cx, |state, _| state.tabs.open_query("", initial));
    Harness {
      view: cx.new(|cx| QueryView::new(app, tab_id, window, cx)),
    }
  });

  cx.update(|window, cx| {
    let editor = root
      .read(cx)
      .view
      .read(cx)
      .editor()
      .read(cx)
      .state()
      .clone();
    editor.update(cx, |input, cx| input.focus(window, cx));
    window.draw(cx).clear(cx);
  });

  let view = root.read_with(cx, |harness, _| harness.view.clone());
  (view, cx)
}

#[gpui_kit::test]
fn tab_accepts_the_selected_keyword(cx: &mut gpui_kit::TestAppContext) {
  let (view, cx) = setup(cx, "");

  cx.simulate_keystrokes("sel");
  cx.run_until_parked();
  cx.update(|window, cx| window.draw(cx).clear(cx));

  let open = view.read_with(cx, |view, cx| view.editor().read(cx).is_completion_open(cx));
  assert!(open, "typing `sel` must open the completion menu");

  cx.simulate_keystrokes("tab");
  cx.run_until_parked();
  cx.update(|window, cx| window.draw(cx).clear(cx));

  let value = view.read_with(cx, |view, cx| view.editor().read(cx).value(cx));
  assert_eq!(
    value, "SELECT",
    "Tab must accept the suggestion, not indent"
  );
}

#[gpui_kit::test]
fn tab_still_indents_without_a_completion_menu(cx: &mut gpui_kit::TestAppContext) {
  let (view, cx) = setup(cx, "");

  cx.simulate_keystrokes("tab");
  cx.run_until_parked();

  let value = view.read_with(cx, |view, cx| view.editor().read(cx).value(cx));
  assert_eq!(
    value, "  ",
    "with no menu, Tab must keep the editor's two-space indent"
  );
}

#[gpui_kit::test]
fn keywords_are_suggested_after_the_first_clause(cx: &mut gpui_kit::TestAppContext) {
  let (view, cx) = setup(cx, "");

  // Type one key at a time: `simulate_keystrokes` inserts a whole string as a
  // single edit and drops standalone spaces, neither of which matches typing.
  for key in ["s", "e", "l", "e", "c", "t", "space", "f", "r", "o"] {
    cx.simulate_keystrokes(key);
    cx.run_until_parked();
  }
  cx.update(|window, cx| window.draw(cx).clear(cx));

  let state = view.read_with(cx, |view, cx| {
    view
      .editor()
      .read(cx)
      .state()
      .read(cx)
      .completion_menu_state()
      .clone()
  });
  let labels = state
    .items
    .iter()
    .map(|item| item.label.clone())
    .collect::<Vec<_>>();
  assert!(
    labels.iter().any(|label| label == "FROM"),
    "`select fro` must offer FROM, got {labels:?}"
  );
}

/// Typing sees the SQL one key at a time (`simulate_keystrokes` of a whole string is one edit).
fn type_keys(cx: &mut VisualTestContext, keys: &[&str]) {
  for key in keys {
    cx.simulate_keystrokes(key);
    cx.run_until_parked();
  }
}

/// Non-duckdb sources: the quote inside `read_csv_auto('…')` opens the file-path menu, and
/// accepting it puts the path between the quotes instead of appending another quote.
#[gpui_kit::test]
fn quote_offers_the_source_file_path(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let (root, cx) = cx.add_window_view(|window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let db_id = app.update(cx, |state, cx| {
      state.open_source(DialectPayload::file("C:\\data\\a.csv"), cx)
    });
    let tab_id = app.update(cx, |state, _| state.tabs.open_query(&db_id, ""));
    Harness {
      view: cx.new(|cx| QueryView::new(app, tab_id, window, cx)),
    }
  });

  cx.update(|window, cx| {
    let editor = root
      .read(cx)
      .view
      .read(cx)
      .editor()
      .read(cx)
      .state()
      .clone();
    editor.update(cx, |input, cx| input.focus(window, cx));
    window.draw(cx).clear(cx);
  });

  let view = root.read_with(cx, |harness, _| harness.view.clone());
  type_keys(
    cx,
    &[
      "s", "e", "l", "e", "c", "t", "space", "*", "space", "f", "r", "o", "m", "space", "r", "e",
      "a", "d", "_", "c", "s", "v", "_", "a", "u", "t", "o", "(", "'",
    ],
  );
  cx.update(|window, cx| window.draw(cx).clear(cx));

  assert!(
    view.read_with(cx, |view, cx| view.editor().read(cx).is_completion_open(cx)),
    "csv 数据源在引号后必须弹出完整路径"
  );
  let labels = view.read_with(cx, |view, cx| {
    view
      .editor()
      .read(cx)
      .state()
      .read(cx)
      .completion_menu_state()
      .items
      .iter()
      .map(|item| item.label.clone())
      .collect::<Vec<_>>()
  });
  assert!(
    labels.iter().any(|label| label == "C:/data/a.csv"),
    "候选里必须有当前文件的完整路径, got {labels:?}"
  );

  cx.simulate_keystrokes("tab");
  cx.run_until_parked();
  cx.update(|window, cx| window.draw(cx).clear(cx));

  let value = view.read_with(cx, |view, cx| view.editor().read(cx).value(cx));
  assert_eq!(
    value, "select * from read_csv_auto('C:/data/a.csv')",
    "路径必须落在引号之间, 且不能多插一个引号"
  );
}
