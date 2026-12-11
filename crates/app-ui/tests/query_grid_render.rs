//! Regression tests for "the query returned rows but the grid drew none".
//!
//! Asserting only the data path is not enough: with 100 rows in `view.data`, the grid can still
//! render a single header if an outer container centres it on the cross axis - `DataTable` then
//! collapses to the header band. That is exactly what happened: `TableView` wrapped the grid
//! in `h_flex()`, and gpui-base's `h_flex()` centres its children (see `styled.rs`), leaving
//! the table 34px tall and permanently blank.
//!
//! So these tests really paint a frame in a **headless window** and read the element bounds the
//! table registers in `gpui_base::test_support::snapshots`:
//!
//! 1. `table-inner` must be far taller than the header band (the body got the remaining space);
//! 2. at least some cells must be laid out (widths and visible range are sane).
//!
//! The data is a real DuckDB file queried through `DbService`, with a name containing a space
//! (`voucher number`) and int / varchar / date / double columns, like the reported ledger table.
//!
//! The query-tab case exercises `QueryView`: its editor and result area are split by a
//! draggable `v_resizable`; if that split collapses to zero, the grid is blank again.

use std::sync::Arc;

use app_service::dialect::DialectPayload;
use app_ui::components::data_grid::DataGridDelegate;
use app_ui::format::FormatConfig;
use app_ui::state::AppState;
use app_ui::table_data::TableData;
use app_ui::table_data::TableViewState;
use app_ui::views::query_view::QueryView;
use app_ui::views::table_view::TableView;
use gpui_kit::base::test_support;
use gpui_kit::component::table::{DataTable, TableDelegate as _, TableState};
use gpui_kit::{
  AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
  div, px,
};

struct Harness {
  view: Entity<TableView>,
}

impl Render for Harness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    // Like `AppRoot`'s content area: give the table a parent with a definite size.
    div().size_full().child(self.view.clone())
  }
}

/// Host for a query tab: `QueryView` owns the editor / result split.
struct QueryHarness {
  view: Entity<QueryView>,
}

impl Render for QueryHarness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(self.view.clone())
  }
}

fn seed_db(dir: &tempfile::TempDir) -> DialectPayload {
  let path = dir.path().join("ledger.duckdb");
  {
    let conn = duckdb::Connection::open(&path).unwrap();
    conn
      .execute_batch(
        r#"
        create table t1 (
          year integer,
          month integer,
          "voucher number" varchar,
          "voucher line" integer,
          date date,
          amount double,
          created_time varchar
        );
        insert into t1
        select 2026, ((i % 12) + 1), 'VN-' || i, (i % 5) + 1,
               date '2026-01-01' + cast(i as integer), i * 1.5,
               '2004-01-23 06:39:30 +08:00'
        from range(1, 101) t(i);
        "#,
      )
      .unwrap();
  }
  DialectPayload::duckdb(path.to_string_lossy().to_string())
}

/// The header stacks the column name over its type (DataGrip style), so the band has to be
/// taller than a body row.
///
/// `DataTable::header_row_height` is the only thing that makes it so: without it the band keeps
/// the body row's 32 px and the header cell clips the type line away, which reads exactly like
/// "the type is missing" - the bug this header was built to fix.
#[gpui_kit::test]
fn the_header_band_holds_two_lines(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);

  let (_root, cx) = cx.add_window_view(move |window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let db_id = app.update(cx, |state, cx| state.open_source(payload, cx));

    let state = TableViewState::new_query(&db_id, "select * from t1", true, "结果");
    let view = cx.new(|cx| TableView::new(app, state, window, cx));
    view.update(cx, |view, cx| {
      view.set_query("select * from t1 limit 100", true, cx);
    });

    Harness { view }
  });
  cx.run_until_parked();

  let headers = cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .filter(|snapshot| format!("{:?}", snapshot.path().last()).contains("col-header"))
      .map(|snapshot| snapshot.bounds().size.height)
      .collect::<Vec<_>>()
  });

  assert!(!headers.is_empty(), "表头单元格必须画出来");
  // 14 px 名字(23)+ 2 px 间隙 + 10.5 px 类型(17)= 42, 再留上下各 2 px.
  assert!(
    headers.iter().all(|height| *height >= px(44.)),
    "表头要放得下名字和类型两行, 实测高度: {headers:?}"
  );
}

#[gpui_kit::test]
fn query_result_rows_are_laid_out(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);

  let (root, cx) = cx.add_window_view(move |window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let db_id = app.update(cx, |state, cx| state.open_source(payload, cx));

    let state = TableViewState::new_query(&db_id, "select * from t1", true, "结果");
    let view = cx.new(|cx| TableView::new(app, state, window, cx));
    view.update(cx, |view, cx| {
      view.set_query("select * from t1 limit 100", true, cx);
    });

    Harness { view }
  });

  // Wait for the background query, then paint one frame.
  cx.run_until_parked();
  let (rows, inner_height, cell_heights) = cx.update(|window, cx| {
    window.draw(cx).clear(cx);

    let mut inner_height = px(0.);
    let mut cell_heights = Vec::new();
    for snapshot in test_support::snapshots(window) {
      let name = format!("{:?}", snapshot.path().last());
      if name.contains("table-inner") {
        inner_height = snapshot.bounds().size.height;
      } else if name.contains("table-cell-") {
        cell_heights.push(snapshot.bounds().size.height);
      }
    }

    let rows = root.read(cx).view.read(cx).view.data.row_count();
    (rows, inner_height, cell_heights)
  });

  assert_eq!(rows, 100, "后台查询必须把 100 行放进 TableData");
  assert!(
    inner_height > px(200.),
    "表格数据区必须拿到剩余高度(当前 {inner_height}, 接近一个表头高度就说明\
     外层容器在交叉轴居中了它)"
  );
  assert!(
    cell_heights
      .iter()
      .filter(|height| **height > px(0.))
      .count()
      > 10,
    "应当有多个单元格被排布出来, 实际高度: {cell_heights:?}"
  );
}

/// The query-tab split: editor 240px, result area gets the rest.
///
/// The divider is `v_resizable`. This only pins "the result area gets height with the default
/// layout" - dragging itself belongs to `ResizablePanelGroup`. If the split collapses (wrong
/// panel `size_range`, or the group has no definite height), `table-inner` falls back to the
/// header band and this test fails.
#[gpui_kit::test]
fn query_tab_split_leaves_room_for_the_grid(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);

  let (_root, cx) = cx.add_window_view(move |window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let db_id = app.update(cx, |state, cx| state.open_source(payload, cx));
    let tab_id = app.update(cx, |state, _| {
      state.tabs.open_query(&db_id, "select * from t1")
    });

    let view = cx.new(|cx| QueryView::new(app, tab_id, window, cx));
    view.update(cx, |view, cx| view.run(false, window, cx));
    QueryHarness { view }
  });

  cx.run_until_parked();
  let inner_height = cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .filter(|snapshot| {
        let name = format!("{:?}", snapshot.path().last());
        name.contains("table-inner")
      })
      .map(|snapshot| snapshot.bounds().size.height)
      .next()
      .unwrap_or(px(0.))
  });

  assert!(
    inner_height > px(300.),
    "查询标签里结果区必须留出足够高度(当前 {inner_height}).\
     1080 高的窗口扣掉工具栏 38、编辑器 240、结果标签 32 之后应远大于 300;\
     接近 32 说明分割把结果区压成了表头高度"
  );
}

/// A failed query draws the error block **instead of** the grid (design 0005).
///
/// Before this, the error was a second bar above the grid, so the grid still rendered its own
/// "No data" underneath - two contradictory statements on one screen. The assertion is the
/// absence of `table-inner`: no grid, therefore no empty state inside it.
#[gpui_kit::test]
fn a_failed_query_draws_no_grid(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);

  let app: Entity<AppState> = cx.update(|cx| cx.new(AppState::new));
  let app_for_view = app.clone();
  let (_root, cx) = cx.add_window_view(move |window, cx| {
    let db_id = app_for_view.update(cx, |state, cx| state.open_source(payload, cx));
    // `form` instead of `from`: a parse error, the case the screenshot showed.
    let tab_id = app_for_view.update(cx, |state, _| {
      state.tabs.open_query(&db_id, "select * form t1")
    });

    let view = cx.new(|cx| QueryView::new(app_for_view.clone(), tab_id, window, cx));
    view.update(cx, |view, cx| view.run(false, window, cx));
    QueryHarness { view }
  });

  cx.run_until_parked();
  let grid_height = cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .filter(|snapshot| format!("{:?}", snapshot.path().last()).contains("table-inner"))
      .map(|snapshot| snapshot.bounds().size.height)
      .next()
      .unwrap_or(px(0.))
  });

  assert_eq!(
    grid_height,
    px(0.),
    "查询失败时不该画出表格: 表格一出现, 它自带的空状态就会和错误块一起说两句话"
  );

  // The same sentence must not also become a toast (and a bell entry): the error block is the
  // one place it lives. Notices stay for failures that have no in-place surface.
  let unread = cx.update(|_, cx| app.read(cx).unread_notices());
  assert_eq!(
    unread, 0,
    "查询失败只应出现在错误块里, 不该再推一条通知 -> toast"
  );
}

/// Column widths must come from measuring content, not from guessing a type.
///
/// The reported symptom was "the rightmost values are cut off": `created_time` is a VARCHAR,
/// and the type-based 170px cannot hold `2004-01-23 06:39:30 +08:00` (~190px), so the cell was
/// clipped and the (now removed) value viewer was the only way to read it.
///
/// This queries a real db, builds the delegate and reads back the width it computed.
#[gpui_kit::test]
fn long_text_columns_are_measured_not_guessed(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);
  let result = pollster::block_on(app_service::DbService::new().query(
    "select * from t1 limit 100".to_string(),
    0,
    0,
    &payload,
  ))
  .unwrap();
  let data = Arc::new(TableData::from_result(result));

  let column_ix = data
    .schema()
    .fields()
    .iter()
    .position(|field| field.name() == "created_time")
    .expect("seed 数据里必须有 created_time");

  let (view, cx) = cx.add_window_view({
    let data = data.clone();
    move |window, cx| GridHarness {
      state: cx.new(|cx| {
        TableState::new(
          DataGridDelegate::new(
            data,
            FormatConfig::default(),
            None,
            app_service::i18n::Locale::ZhHans,
          ),
          window,
          cx,
        )
      }),
    }
  });

  let width = cx.update(|_, cx| {
    let state = view.read(cx).state.clone();
    // Delegate column 0 is the row-number gutter, so data column N sits at N + 1.
    state.read(cx).delegate().column(column_ix + 1, cx).width
  });

  assert!(
    width > px(200.),
    "created_time 列宽只有 {width}(第 {column_ix} 列), 装不下 \
     `2004-01-23 06:39:30 +08:00`;说明列宽又退回了按类型猜的常数"
  );
}

struct GridHarness {
  state: Entity<TableState<DataGridDelegate>>,
}

impl Render for GridHarness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(DataTable::new(&self.state))
  }
}

/// When the table is wider than the viewport, the rightmost column must be reachable.
///
/// The case above makes widths accurate, but if horizontal scrolling is broken accurate widths
/// are invisible too - hence this pins "can scroll there": after `scroll_to_col(last)`,
/// `visible_range().cols` must contain the last column.
#[gpui_kit::test]
fn the_rightmost_column_can_be_scrolled_to(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let payload = seed_db(&dir);
  let sql = format!(
    "select {} from t1",
    (0..40)
      .map(|i| format!("created_time as c{i}"))
      .collect::<Vec<_>>()
      .join(", ")
  );
  let result =
    pollster::block_on(app_service::DbService::new().query(sql, 0, 0, &payload)).unwrap();
  let data = Arc::new(TableData::from_result(result));
  // Delegate column 0 is the row-number gutter; the last data column is one past the batch.
  let last = data.column_count();

  let (view, cx) = cx.add_window_view(move |window, cx| GridHarness {
    state: cx.new(|cx| {
      TableState::new(
        DataGridDelegate::new(
          data,
          FormatConfig::default(),
          None,
          app_service::i18n::Locale::ZhHans,
        ),
        window,
        cx,
      )
    }),
  });

  let cols = cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    let state = view.read(cx).state.clone();
    state.update(cx, |state, cx| state.scroll_to_col(last, cx));
    window.draw(cx).clear(cx);
    state.read(cx).visible_range().cols().clone()
  });

  // The row-number gutter is pinned left, so the horizontal range counts only scrollable
  // columns: delegate column N is scrollable index N - 1.
  let last_scrollable = last - 1;
  assert!(
    cols.contains(&last_scrollable),
    "40 列 × 约 250px 一定超宽, 滚到最后一列后可见列区间是 {cols:?}, \
     说明横向滚动没有把最右边的数据带出来"
  );
}
