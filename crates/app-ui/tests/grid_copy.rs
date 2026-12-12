//! Ctrl-C on the result grid must copy the selection to the clipboard.
//!
//! The report that started this was "pressing Ctrl-C copies a screenshot": the grid had no
//! clipboard path at all, so the system clipboard kept whatever the screenshot tool had left
//! in it. The whole chain is what these tests cover, because any single missing link looks
//! identical to the user:
//!
//! 1. a press on a cell selects it **and** gives the table focus;
//! 2. `Ctrl-C` is bound to Kit's `DataTable` key context, so it only fires while the grid is
//!    focused (the SQL editor keeps its own Ctrl-C for text);
//! 3. the delegate's rectangle becomes clipboard text: one cell verbatim, anything larger as
//!    comma-separated CSV without the `#` gutter;
//! 4. the row-number gutter selects whole rows, a header click the whole column, the `#` corner
//!    the whole page.
//!
//! Real pointer dispatch and a real key dispatch: the focus transfer is exactly the part a unit
//! test cannot see.

use app_service::dialect::DialectPayload;
use app_ui::state::AppState;
use app_ui::table_data::TableViewState;
use app_ui::views::table_view::TableView;
use gpui_kit::base::test_support;
use gpui_kit::component::FocusableExt as _;
use gpui_kit::{
  AppContext as _, Bounds, Context, Entity, IntoElement, Modifiers, MouseButton,
  ParentElement as _, Pixels, Render, Styled as _, VisualTestContext, Window, div, point, px,
};

struct Harness {
  view: Entity<TableView>,
  /// Keeps the DuckDB file alive for the whole test: the connection is opened per query, so a
  /// dropped `TempDir` turns every later query into "0 rows" instead of a failure.
  _dir: tempfile::TempDir,
}

impl Render for Harness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(self.view.clone())
  }
}

/// Three rows, one of them with a comma in the value: the case that splits a naive CSV.
fn seed_db(dir: &tempfile::TempDir) -> DialectPayload {
  let path = dir.path().join("copy.duckdb");
  {
    let conn = duckdb::Connection::open(&path).unwrap();
    conn
      .execute_batch(
        r#"
        create table t (id integer, name varchar);
        insert into t values (1, 'Amber, Cook'), (2, 'Sandra Price'), (3, 'Koo Sze Yu');
        "#,
      )
      .unwrap();
  }
  DialectPayload::duckdb(path.to_string_lossy().to_string())
}

fn open(cx: &mut gpui_kit::TestAppContext) -> &mut VisualTestContext {
  open_with_view(cx).1
}

/// [`open`], plus the `TableView` entity: some assertions read flags off the view itself.
fn open_with_view(
  cx: &mut gpui_kit::TestAppContext,
) -> (Entity<TableView>, &mut VisualTestContext) {
  cx.update(app_ui::init);
  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);

  let (root, cx) = cx.add_window_view(move |window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let db_id = app.update(cx, |state, cx| state.open_source(payload, cx));
    let state = TableViewState::new_query(&db_id, "select * from t", true, "结果");
    let view = cx.new(|cx| TableView::new(app, state, window, cx));
    view.update(cx, |view, cx| {
      view.set_query("select * from t limit 100", true, cx);
    });
    Harness { view, _dir: dir }
  });
  cx.run_until_parked();
  let view = cx.update(|_, cx| root.read(cx).view.clone());
  (view, cx)
}

/// Element id of a grid cell as `test_support` prints it.
///
/// gpui-kit 0.13 packs the row and column into one `u64` (`row << 32 | col`) under the single
/// name `table-cell`, so the fixed `#` gutter and the scrollable columns use the same shape.
fn cell_id(row: usize, col: usize) -> String {
  format!(
    "NamedInteger(\"table-cell\", {})",
    ((row as u64) << 32) | col as u64
  )
}

/// Element id of a column header (delegate column index, so 0 is the `#` corner).
fn header_id(col: usize) -> String {
  format!("NamedInteger(\"col-header\", {col})")
}

fn bounds_of(cx: &mut VisualTestContext, needle: &str) -> Bounds<Pixels> {
  cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .find(|snapshot| format!("{:?}", snapshot.path().last()).contains(needle))
      .unwrap_or_else(|| panic!("找不到 {needle} 的边界"))
      .bounds()
  })
}

/// Click the middle of an element, then press Ctrl-C and hand back the clipboard text.
fn click_and_copy(cx: &mut VisualTestContext, needle: &str) -> Option<String> {
  let bounds = bounds_of(cx, needle);
  let center = point(
    bounds.origin.x + bounds.size.width / 2.,
    bounds.origin.y + bounds.size.height / 2.,
  );
  cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();
  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();
  cx.read_from_clipboard().and_then(|item| item.text())
}

/// One cell copies verbatim - a CSV-quoted `Amber, Cook` would be a surprise here.
#[gpui_kit::test]
fn ctrl_c_on_a_cell_copies_its_value(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  assert_eq!(
    click_and_copy(cx, &cell_id(0, 2)).as_deref(),
    Some("Amber, Cook"),
    "单击一个单元格后 Ctrl-C 必须复制它的值(未加引号)"
  );
}

/// The row-number gutter selects the whole row; copying it produces one CSV line per row,
/// with the `#` column left out and the comma inside a field quoted.
#[gpui_kit::test]
fn ctrl_c_after_clicking_a_row_number_copies_the_whole_row(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  assert_eq!(
    click_and_copy(cx, &cell_id(0, 0)).as_deref(),
    Some("1,\"Amber, Cook\"\n"),
    "点行号应选中整行, 复制为逗号分隔的一行(不包含行号列)"
  );
}

/// Clicking a header selects the whole column, header included: the band is tinted and framed
/// like the cells below it, and the clipboard leads with the column name.
#[gpui_kit::test]
fn clicking_a_header_selects_the_column_and_copies_it(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  // `name` is delegate column 2 (column 0 is the `#` gutter, 1 is `id`).
  let copied = click_and_copy(cx, &header_id(2));
  let text = copied.expect("表头点击后 Ctrl-C 必须有内容");

  let mut lines: Vec<&str> = text.lines().collect();
  assert_eq!(
    lines.first().copied(),
    Some("name"),
    "整列复制必须带列名: {text:?}"
  );
  lines.remove(0);
  lines.sort_unstable();
  assert_eq!(
    lines,
    vec!["\"Amber, Cook\"", "Koo Sze Yu", "Sandra Price"],
    "点表头应选中整列并复制全部行; 表头点击同时排序, 所以不假设行序"
  );
}

/// The `#` corner selects the current page: every row, every column, still without the gutter.
#[gpui_kit::test]
fn clicking_the_corner_selects_the_page(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  let copied = click_and_copy(cx, &header_id(0));
  let text = copied.expect("点 # 角标后 Ctrl-C 必须有内容");

  assert_eq!(
    text.lines().next(),
    Some("id,name"),
    "整页复制也要带表头: {text:?}"
  );
  assert_eq!(
    text.lines().count(),
    4,
    "点左上角应选中整页: 表头行 + 三行数据: {text:?}"
  );
  assert!(
    text.contains("1,\"Amber, Cook\"") && text.contains("3,Koo Sze Yu"),
    "整页复制应是 3 行 x 2 列的逗号分隔文本: {text:?}"
  );
}

/// Shift-click extends from the previous press instead of starting over: the anchor outlives
/// the gesture, so "click A, shift-click C" selects A..C.
#[gpui_kit::test]
fn shift_click_extends_the_selection(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  // First press: (row 0, `name`).
  let first = bounds_of(cx, &cell_id(0, 2));
  let start = point(
    first.origin.x + first.size.width / 2.,
    first.origin.y + first.size.height / 2.,
  );
  cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_up(start, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();

  // Shift-click on row 1: the block grows to rows 0..=1.
  let second = bounds_of(cx, &cell_id(1, 2));
  let end = point(
    second.origin.x + second.size.width / 2.,
    second.origin.y + second.size.height / 2.,
  );
  let shift = Modifiers {
    shift: true,
    ..Modifiers::default()
  };
  cx.simulate_mouse_down(end, MouseButton::Left, shift);
  cx.simulate_mouse_up(end, MouseButton::Left, shift);
  cx.run_until_parked();

  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();

  assert_eq!(
    cx.read_from_clipboard()
      .and_then(|item| item.text())
      .as_deref(),
    Some(
      "\"Amber, Cook\"
Sandra Price
"
    ),
    "Shift 点击应从上次按下的格子扩张选区"
  );
}

/// A drag across cells copies the whole block, one CSV line per row.
#[gpui_kit::test]
fn dragging_across_cells_copies_the_block(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  let from = bounds_of(cx, &cell_id(0, 2));
  let to = bounds_of(cx, &cell_id(1, 2));
  let start = point(
    from.origin.x + from.size.width / 2.,
    from.origin.y + from.size.height / 2.,
  );
  let end = point(
    to.origin.x + to.size.width / 2.,
    to.origin.y + to.size.height / 2.,
  );

  cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
  cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();
  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();

  assert_eq!(
    cx.read_from_clipboard()
      .and_then(|item| item.text())
      .as_deref(),
    Some("\"Amber, Cook\"\nSandra Price\n"),
    "拖选两行一列应复制这两行"
  );
  let _ = (px(0.), point(px(0.), px(0.)));
}

/// `Ctrl-C` must not frame the whole table.
///
/// Kit's `DataTable` draws a focus ring as soon as the table is focused **and** the last input
/// was a keyboard - so the first key pressed in the grid materialised a brass band around the
/// entire table. The grid's only keyboard gesture is `Ctrl-C`, and the selection rectangle
/// already says where the copy will land, so the ring is noise on every copy. Pinned on the flag
/// (`TableView::grid`) because the ring only exists inside Kit's own render pass: it leaves no
/// element id a headless test could look for.
#[gpui_kit::test]
fn ctrl_c_does_not_frame_the_table(cx: &mut gpui_kit::TestAppContext) {
  let (view, cx) = open_with_view(cx);

  let cell = bounds_of(cx, &cell_id(0, 1));
  let center = point(
    cell.origin.x + cell.size.width / 2.,
    cell.origin.y + cell.size.height / 2.,
  );
  cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();
  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();

  assert!(
    !cx.update(|_, cx| view.read(cx).grid().is_focus_ring_enabled()),
    "结果表不该画 Kit 的焦点环: 按 Ctrl-C 时它会在整张表外面闪一圈铜色框"
  );
}

/// A one-row result makes a single clicked cell *look* like a whole selected column in
/// coordinates alone (row 0 to row 0 is every row). The header bit is what keeps them apart, so
/// `select count(*)` still copies its bare number instead of a name line nobody asked for.
#[gpui_kit::test]
fn a_single_cell_in_a_one_row_result_copies_without_a_header(cx: &mut gpui_kit::TestAppContext) {
  let (view, cx) = open_with_view(cx);
  view.update(cx, |view, cx| {
    view.set_query("select * from t where id = 1", true, cx);
  });
  cx.run_until_parked();

  assert_eq!(
    cx.update(|_, cx| view.read(cx).view.data.row_count()),
    1,
    "where id = 1 只该剩一行"
  );
  assert_eq!(
    click_and_copy(cx, &cell_id(0, 2)).as_deref(),
    Some("Amber, Cook"),
    "只有一行时点一格也只是点一格: 不该冒出列名"
  );
}

/// A drag that happens to cover every row is still a drag: no header in the block, so the
/// clipboard stays three bare values.
#[gpui_kit::test]
fn dragging_over_every_row_does_not_grab_the_header(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  let from = bounds_of(cx, &cell_id(0, 2));
  let to = bounds_of(cx, &cell_id(2, 2));
  let start = point(
    from.origin.x + from.size.width / 2.,
    from.origin.y + from.size.height / 2.,
  );
  let end = point(
    to.origin.x + to.size.width / 2.,
    to.origin.y + to.size.height / 2.,
  );
  cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
  cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();
  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();

  let text = cx
    .read_from_clipboard()
    .and_then(|item| item.text())
    .expect("拖选后 Ctrl-C 必须有内容");
  assert_eq!(
    text.lines().count(),
    3,
    "拖满三行不该把表头算进去: {text:?}"
  );
  assert!(
    !text.contains("name"),
    "拖选到底不等于选中整列, 不该带列名: {text:?}"
  );
}

/// The header band is the column selector: press one header and drag sideways to take the
/// neighbouring columns with it, header band included (so the copy leads with both names).
#[gpui_kit::test]
fn dragging_across_headers_selects_the_columns(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  let from = bounds_of(cx, &header_id(1));
  let to = bounds_of(cx, &header_id(2));
  let start = point(
    from.origin.x + from.size.width / 2.,
    from.origin.y + from.size.height / 2.,
  );
  let end = point(
    to.origin.x + to.size.width / 2.,
    to.origin.y + to.size.height / 2.,
  );
  cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
  cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();
  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();

  assert_eq!(
    cx.read_from_clipboard()
      .and_then(|item| item.text())
      .as_deref(),
    Some(
      "id,name
1,\"Amber, Cook\"
2,Sandra Price
3,Koo Sze Yu
"
    ),
    "表头横向拖选应选中两整列, 复制时首行是两个列名"
  );
}

/// Shift-press on a second header extends the column block, the way Shift-click does in the rows.
#[gpui_kit::test]
fn shift_clicking_a_header_extends_the_columns(cx: &mut gpui_kit::TestAppContext) {
  let cx = open(cx);

  let first = bounds_of(cx, &header_id(1));
  let start = point(
    first.origin.x + first.size.width / 2.,
    first.origin.y + first.size.height / 2.,
  );
  cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
  cx.simulate_mouse_up(start, MouseButton::Left, Modifiers::default());
  cx.run_until_parked();

  let second = bounds_of(cx, &header_id(2));
  let end = point(
    second.origin.x + second.size.width / 2.,
    second.origin.y + second.size.height / 2.,
  );
  let shift = Modifiers {
    shift: true,
    ..Modifiers::default()
  };
  cx.simulate_mouse_down(end, MouseButton::Left, shift);
  cx.simulate_mouse_up(end, MouseButton::Left, shift);
  cx.run_until_parked();
  cx.simulate_keystrokes("ctrl-c");
  cx.run_until_parked();

  let text = cx
    .read_from_clipboard()
    .and_then(|item| item.text())
    .expect("Shift 点第二个表头后 Ctrl-C 必须有内容");
  assert_eq!(
    text.lines().next(),
    Some("id,name"),
    "Shift 点表头应从上一个表头扩到这一列: {text:?}"
  );
  assert_eq!(
    text.lines().count(),
    4,
    "两整列 = 表头行 + 三行数据: {text:?}"
  );
}
