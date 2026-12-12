//! The grid's selection must read as **one rectangle**, not as a field of tinted tiles.
//!
//! What the screenshot showed: every cell of the table carried its own small wash with the paper
//! showing through the gutters, the frame floated a few pixels inside the table's own bounds, and
//! a stray brass box sat around the cell Kit still considered "selected". Three separate causes,
//! one look: the selection did not belong to the interface.
//!
//! These tests pin the geometry rather than the colours, because geometry is what a headless test
//! can see: the wash is painted inside the cell's *content* box and has to grow back over the
//! padding, and neighbouring cells of a block have to meet without a gap. A frame that lands
//! eight pixels inside the cell is exactly the "not the same system" read, and no colour can fix
//! it.

use std::sync::Arc;

use app_service::i18n::Locale;
use app_ui::components::data_grid::{DataGridDelegate, GridSelection};
use app_ui::format::FormatConfig;
use app_ui::table_data::TableData;
use arrow::array::{Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use gpui_kit::base::test_support;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::{
  AppContext as _, Bounds, Context, Entity, IntoElement, Modifiers, MouseButton,
  ParentElement as _, Pixels, Point, Render, Styled as _, VisualTestContext, Window, div, point,
  px,
};

struct Harness {
  state: Entity<TableState<DataGridDelegate>>,
}

impl Render for Harness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(DataTable::new(&self.state))
  }
}

/// Four columns, three rows: enough to have a neighbour on both axes.
fn data() -> Arc<TableData> {
  let schema = Arc::new(Schema::new(vec![
    Field::new("id", DataType::Int64, true),
    Field::new("name", DataType::Utf8, true),
    Field::new("email", DataType::Utf8, true),
    Field::new("city", DataType::Utf8, true),
  ]));
  let batch = RecordBatch::try_new(
    schema,
    vec![
      Arc::new(Int64Array::from(vec![1001, 1002, 1003])),
      Arc::new(StringArray::from(vec![
        "Qian Ziyi",
        "Sandra Price",
        "Koo Sze Yu",
      ])),
      Arc::new(StringArray::from(vec![
        "ziyi13@icloud.com",
        "sandrap7@yahoo.com",
        "syk9@yahoo.com",
      ])),
      Arc::new(StringArray::from(vec!["Hangzhou", "Kuching", "Taipei"])),
    ],
  )
  .expect("构建测试批次");
  Arc::new(TableData {
    batch,
    total: 3,
    sql: None,
    elapsed_ms: 0,
  })
}

fn open(cx: &mut gpui_kit::TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
  cx.update(app_ui::init);
  let (root, cx) = cx.add_window_view(|window, cx| Harness {
    state: cx.new(|cx| {
      TableState::new(
        DataGridDelegate::new(data(), FormatConfig::default(), None, Locale::ZhHans),
        window,
        cx,
      )
      .cell_selectable(true)
      .row_header(false)
      .col_resizable(true)
      .col_movable(true)
      .sortable(true)
    }),
  });
  cx.run_until_parked();
  (root, cx)
}

/// Element id of a body cell as `test_support` prints it.
///
/// gpui-kit 0.13 packs the row and column into one `u64` (`row << 32 | col`) under the single
/// name `table-cell`, so the fixed `#` gutter and the scrollable columns use the same shape.
fn cell_id(row: usize, col: usize) -> String {
  format!(
    "NamedInteger(\"table-cell\", {})",
    ((row as u64) << 32) | col as u64
  )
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

/// Bounds of every observed element whose id contains `needle`, top-to-bottom, left-to-right.
fn all_bounds(cx: &mut VisualTestContext, needle: &str) -> Vec<Bounds<Pixels>> {
  let mut found = cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .filter(|snapshot| format!("{:?}", snapshot.path().last()).contains(needle))
      .map(|snapshot| snapshot.bounds())
      .collect::<Vec<_>>()
  });
  found.sort_by(|a, b| {
    (a.origin.y.as_f32(), a.origin.x.as_f32())
      .partial_cmp(&(b.origin.y.as_f32(), b.origin.x.as_f32()))
      .unwrap_or(std::cmp::Ordering::Equal)
  });
  found
}

fn click(cx: &mut VisualTestContext, at: Point<Pixels>, modifiers: Modifiers) {
  cx.simulate_mouse_down(at, MouseButton::Left, modifiers);
  cx.simulate_mouse_up(at, MouseButton::Left, modifiers);
  cx.run_until_parked();
}

fn center(bounds: Bounds<Pixels>) -> Point<Pixels> {
  point(
    bounds.origin.x + bounds.size.width / 2.,
    bounds.origin.y + bounds.size.height / 2.,
  )
}

fn shift() -> Modifiers {
  Modifiers {
    shift: true,
    ..Modifiers::default()
  }
}

/// The wash has to cover the cell it belongs to.
///
/// It is painted inside the cell's content box, while the cell box also owns 8 px of horizontal
/// and 4 px of vertical padding. Anything short of that shows as a paper gutter around every
/// selected cell, and the frame stops lining up with the table's own edges.
#[gpui_kit::test]
fn the_selection_fill_covers_the_whole_cell(cx: &mut gpui_kit::TestAppContext) {
  let (_root, cx) = open(cx);

  let cell = bounds_of(cx, &cell_id(0, 2));
  click(cx, center(cell), Modifiers::default());

  let fills = all_bounds(cx, "grid-selection");
  assert_eq!(fills.len(), 1, "单击一格只该画出一块选区");
  let fill = fills[0];

  assert!(
    (fill.origin.x - cell.origin.x).abs() < px(1.)
      && (fill.origin.y - cell.origin.y).abs() < px(1.),
    "选区原点 {:?} 与单元格原点 {:?} 不一致: 底色只盖住了内容盒子, 没有铺满内边距, \
     于是整块选区变成一格一块、格间露着纸色",
    fill.origin,
    cell.origin
  );
  assert!(
    (fill.size.width - cell.size.width).abs() < px(1.),
    "选区宽度 {:?} 与单元格宽度 {:?} 不一致: 横向没有铺满内边距",
    fill.size.width,
    cell.size.width
  );
  assert!(
    (fill.size.height - cell.size.height).abs() < px(1.),
    "选区高度 {:?} 与单元格高度 {:?} 不一致: 纵向没有铺满内边距",
    fill.size.height,
    cell.size.height
  );
}

/// A block must be contiguous: two neighbouring selected cells share one edge, no paper between.
#[gpui_kit::test]
fn neighbouring_selected_cells_meet_edge_to_edge(cx: &mut gpui_kit::TestAppContext) {
  let (_root, cx) = open(cx);

  let first = bounds_of(cx, &cell_id(0, 2));
  click(cx, center(first), Modifiers::default());
  let second = bounds_of(cx, &cell_id(0, 3));
  click(cx, center(second), shift());

  let fills = all_bounds(cx, "grid-selection");
  assert_eq!(fills.len(), 2, "拖选两格应当有两块底色: {fills:?}");
  let (left, right) = (fills[0], fills[1]);
  assert!(
    (left.origin.x + left.size.width - right.origin.x).abs() < px(1.),
    "相邻两格的底色之间留了 {:?} 的缝隙: 选区又变成了一格一格的小色块",
    right.origin.x - (left.origin.x + left.size.width)
  );
}

/// The header of a wholly selected column is tinted from edge to edge, not just behind its label.
///
/// The label box is narrower than the cell (the sort arrow owns the trailing lane), so an
/// `inset_0` fill left a floating tile in a band of equal-width cells - part of why a selected
/// column looked foreign to the rest of the interface.
#[gpui_kit::test]
fn the_column_header_fill_spans_the_column(cx: &mut gpui_kit::TestAppContext) {
  let (_root, cx) = open(cx);

  let header = bounds_of(cx, "NamedInteger(\"col-header\", 2)");
  click(cx, center(header), Modifiers::default());

  let fills = all_bounds(cx, "grid-header-fill");
  assert_eq!(fills.len(), 1, "整列选中时表头只该有一块底色: {fills:?}");
  let fill = fills[0];
  assert!(
    (fill.origin.x - header.origin.x).abs() < px(1.),
    "表头底色左侧差了 {:?}",
    fill.origin.x - header.origin.x
  );
  assert!(
    fill.origin.x + fill.size.width >= header.origin.x + header.size.width - px(1.),
    "表头底色右侧短了 {:?}: 只盖住了文字, 没盖到单元格右边缘",
    header.origin.x + header.size.width - (fill.origin.x + fill.size.width)
  );
}

/// Right click marks what the context menu is about to act on.
///
/// Kit used to draw a faint outline on `right_clicked_cell`; that outline lives on the cell
/// overlay we switched off, so the grid has to say the same thing with its own selection.
#[gpui_kit::test]
fn right_click_selects_the_cell_it_acts_on(cx: &mut gpui_kit::TestAppContext) {
  let (root, cx) = open(cx);

  let first = bounds_of(cx, &cell_id(0, 2));
  click(cx, center(first), Modifiers::default());

  let other = bounds_of(cx, &cell_id(1, 3));
  cx.simulate_mouse_down(center(other), MouseButton::Right, Modifiers::default());
  cx.run_until_parked();

  let selection = cx.update(|_, cx| root.read(cx).state.read(cx).delegate().selection());
  assert_eq!(
    selection,
    Some(GridSelection {
      rows: (1, 1),
      cols: (3, 3),
      header: false
    }),
    "右键点在选区外面时选区必须跟过去: 否则菜单说的是 A 格, 选中的还是 B 格"
  );
}

/// Right-clicking *inside* the block must keep the block: the menu copies the whole selection.
#[gpui_kit::test]
fn right_click_inside_the_block_keeps_it(cx: &mut gpui_kit::TestAppContext) {
  let (root, cx) = open(cx);

  let first = bounds_of(cx, &cell_id(0, 2));
  click(cx, center(first), Modifiers::default());
  let second = bounds_of(cx, &cell_id(1, 3));
  click(cx, center(second), shift());

  let inside = bounds_of(cx, &cell_id(0, 3));
  cx.simulate_mouse_down(center(inside), MouseButton::Right, Modifiers::default());
  cx.run_until_parked();

  let selection = cx.update(|_, cx| root.read(cx).state.read(cx).delegate().selection());
  assert_eq!(
    selection,
    Some(GridSelection {
      rows: (0, 1),
      cols: (2, 3),
      header: false
    }),
    "右键落在选区内部时不能把选区缩成一格 - 菜单复制的是整块"
  );
}
