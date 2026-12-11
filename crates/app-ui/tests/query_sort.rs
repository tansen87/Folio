//! 查询结果的表头排序必须真的到达数据库(迁移文档 §11.1「表格: …排序…」)。
//!
//! 表头点击只改 `TableViewState::order_by`, 行序来自 SQL; 而语句结果走的是
//! `paging_query(sql, limit, offset)` —— 它原本压根不接 order by, 于是点表头只是"把同一条
//! SQL 再跑一遍": 箭头动了、行序没动。
//!
//! 这里用真实 DuckDB 文件而不是假数据, 因为漏掉的正是
//! `select * from (<用户语句>) ____ order by … limit … offset …` 这一层包装;
//! 假数据在 `TableData` 里直接构造, 永远测不出这一层。

use app_service::dialect::DialectPayload;
use app_ui::state::AppState;
use app_ui::table_data::{OrderBy, TableViewState};
use app_ui::views::table_view::TableView;
use gpui_kit::{
  AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
  div,
};

/// 挂一个 `TableView`, 和 `AppRoot` 的内容区一样给一个确定尺寸的父容器。
struct Harness {
  view: Entity<TableView>,
}

impl Render for Harness {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(self.view.clone())
  }
}

#[gpui_kit::test]
fn header_sort_on_a_query_result_reorders_the_rows(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("sortable.duckdb");
  {
    let conn = duckdb::Connection::open(&path).unwrap();
    conn
      .execute_batch(
        r#"
        create table t (id integer, name varchar);
        insert into t select i::integer, 'n' || i from range(1, 11) t(i);
        "#,
      )
      .unwrap();
  }
  let payload = DialectPayload::duckdb(path.to_string_lossy().to_string());

  let (root, cx) = cx.add_window_view(move |window, cx| {
    let app: Entity<AppState> = cx.new(AppState::new);
    let db_id = app.update(cx, |state, cx| state.open_source(payload, cx));

    let state = TableViewState::new_query(&db_id, "select id, name from t", true, "结果");
    let view = cx.new(|cx| TableView::new(app, state, window, cx));
    view.update(cx, |view, cx| {
      // `TableDelegate::perform_sort` 落地后就是这个状态: 先写 order_by, 再重新查询。
      view.view.order_by = Some(OrderBy {
        column: "id".to_string(),
        desc: true,
      });
      view.refresh(cx);
    });

    Harness { view }
  });

  // 等后台查询落地。
  cx.run_until_parked();

  let (ids, rows) = cx.update(|_window, cx| {
    let data = root.read(cx).view.read(cx).view.data.clone();
    let ids: Vec<i32> = data
      .column(0)
      .and_then(|col| col.as_any().downcast_ref::<arrow::array::Int32Array>())
      .map(|col| col.values().to_vec())
      .unwrap_or_default();
    (ids, data.row_count())
  });

  assert_eq!(rows, 10, "查询结果必须落进 TableData");
  assert_eq!(
    ids,
    (1..=10).rev().collect::<Vec<i32>>(),
    "表头排序必须让数据库返回 id 降序的行, 而不是原样再查一遍"
  );
}
