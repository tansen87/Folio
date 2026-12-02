//! 表格数据模型（P1-5 / P1-6）：`RecordBatch` + 分页/排序状态。
//!
//! 关键约束（§8.3）：**不要把整个 `RecordBatch` 预先转成 `Vec<Vec<String>>`**。
//! 10 万行 × 12 列就是 120 万个 `String`，仅分配就足够把滚动打成幻灯片。
//! 这里只保留 `Arc<RecordBatch>`，每次渲染按需读取可见单元格。
//!
//! 单元格文本在 [`crate::format`] 中计算；本模块只负责「哪一行是第几行」
//! 这类簿记，因此可以完全脱离 `gpui` 做单元测试。

use std::sync::Arc;

use app_service::QueryResult;
use arrow::array::ArrayRef;
use arrow::datatypes::{DataType, SchemaRef};
use arrow::record_batch::RecordBatch;

/// 排序状态，对应旧版 `OrderByType { name, desc }`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBy {
  pub column: String,
  pub desc: bool,
}

impl OrderBy {
  /// 转成 SQL 片段的 `order by` 子句内容（不含关键字本身）。
  pub fn to_sql(&self) -> String {
    let direction = if self.desc { "desc" } else { "asc" };
    format!("{} {direction}", quote_ident(&self.column))
  }

  /// 列头点击的三态循环：默认 → 升序 → 降序 → 默认。
  ///
  /// 与 Kit `DataTable` 的 `ColumnSort` 顺序一致，避免两处状态不同步。
  pub fn cycle(current: Option<&OrderBy>, column: &str) -> Option<OrderBy> {
    match current {
      Some(order) if order.column == column && !order.desc => Some(OrderBy {
        column: column.to_string(),
        desc: true,
      }),
      Some(order) if order.column == column => None,
      _ => Some(OrderBy {
        column: column.to_string(),
        desc: false,
      }),
    }
  }
}

/// 标识符加引号。DuckDB 用双引号；带空格或关键字的列名必须包起来，
/// 否则 `order by` 会语法错误。
fn quote_ident(name: &str) -> String {
  if name.chars().all(|c| c.is_alphanumeric() || c == '_')
    && name.chars().next().is_some_and(|c| !c.is_ascii_digit())
  {
    name.to_string()
  } else {
    format!("\"{}\"", name.replace('"', "\"\""))
  }
}

/// 一页数据 + 分页簿记。
#[derive(Debug, Clone)]
pub struct TableData {
  pub batch: RecordBatch,
  pub total: usize,
  pub sql: Option<String>,
  pub elapsed_ms: u128,
}

impl TableData {
  pub fn from_result(result: QueryResult) -> Self {
    Self {
      batch: result.batch,
      total: result.total,
      sql: result.sql,
      elapsed_ms: result.elapsed_ms,
    }
  }

  pub fn empty() -> Self {
    Self {
      batch: RecordBatch::new_empty(Arc::new(arrow::datatypes::Schema::empty())),
      total: 0,
      sql: None,
      elapsed_ms: 0,
    }
  }

  pub fn schema(&self) -> SchemaRef {
    self.batch.schema()
  }

  pub fn row_count(&self) -> usize {
    self.batch.num_rows()
  }

  pub fn column_count(&self) -> usize {
    self.batch.num_columns()
  }

  pub fn is_empty(&self) -> bool {
    self.batch.num_columns() == 0
  }

  /// 按索引取列。越界返回 `None`，不 panic——渲染路径上 panic 会杀掉窗口。
  pub fn column(&self, index: usize) -> Option<&ArrayRef> {
    self.batch.columns().get(index)
  }

  /// 列名。返回 `&self` 内的引用：`RecordBatch::schema()` 返回的是共享
  /// `Arc<Schema>`，但它的临时值活不过函数体，所以这里改为先在 `self` 上
  /// 拿到 schema 再借用。
  pub fn column_name(&self, index: usize) -> Option<&str> {
    self
      .batch
      .schema_ref()
      .fields()
      .get(index)
      .map(|field| field.name().as_str())
  }

  /// 列类型。
  pub fn column_type(&self, index: usize) -> Option<&DataType> {
    self
      .batch
      .schema_ref()
      .fields()
      .get(index)
      .map(|field| field.data_type())
  }

  /// 复制选区为 CSV（右键「Copy as CSV」）。
  ///
  /// `rows`/`cols` 是行号与列号的闭区间；任一为空则返回空串。
  pub fn selection_as_csv(&self, rows: &[usize], cols: &[usize]) -> String {
    if rows.is_empty() || cols.is_empty() {
      return String::new();
    }

    let mut out = String::new();
    for &row in rows {
      let mut first = true;
      for &col in cols {
        if !first {
          out.push(',');
        }
        first = false;
        if let Some(array) = self.column(col) {
          out.push_str(&crate::format::cell_copy_text(array, row));
        }
      }
      out.push('\n');
    }
    out
  }
}

/// 分页簿记。页码从 1 开始，与旧版 `pagination` 组件一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pagination {
  pub page: usize,
  pub per_page: usize,
  pub total: usize,
}

impl Default for Pagination {
  fn default() -> Self {
    Self {
      page: 1,
      // 旧版 `perPage` 默认 500。
      per_page: 500,
      total: 0,
    }
  }
}

impl Pagination {
  pub fn total_pages(&self) -> usize {
    if self.per_page == 0 {
      return 1;
    }
    self.total.div_ceil(self.per_page).max(1)
  }

  pub fn offset(&self) -> usize {
    self.page.saturating_sub(1) * self.per_page
  }

  /// 切换页码；超出范围时夹到合法区间。返回是否真的变化。
  pub fn set_page(&mut self, page: usize) -> bool {
    let target = page.clamp(1, self.total_pages());
    if target == self.page {
      return false;
    }
    self.page = target;
    true
  }

  pub fn set_per_page(&mut self, per_page: usize) -> bool {
    let per_page = per_page.max(1);
    if per_page == self.per_page {
      return false;
    }
    self.per_page = per_page;
    // 每页条数变大后当前页可能越界，回到第一页最不容易让人迷失。
    self.page = 1;
    true
  }

  pub fn update_total(&mut self, total: usize) {
    self.total = total;
    let pages = self.total_pages();
    if self.page > pages {
      self.page = pages;
    }
  }

  /// 当前页的行号范围（用于「本页第 X–Y 行」这类状态栏文案）。
  pub fn range(&self) -> (usize, usize) {
    let start = self.offset();
    let end = (start + self.per_page).min(self.total);
    (start, end)
  }
}

/// 数据来源。决定 `refresh()` 走哪条 service 方法。
///
/// 迁移前这是两个组件（`TableView` / `QueryView`）各自实现的一套分页与工具栏，
/// 两者除了「参数怎么拼」之外完全一样。这里把差异收敛成一个枚举，表格、
/// 工具栏、值查看器、导出按钮全部复用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuerySource {
  /// 打开一张表：走 `query_table`，`where` / `order by` 由工具栏编辑。
  Table {
    /// 表名或表函数表达式（csv / parquet 会被改写成 `read_csv_auto(...)`）。
    table: String,
    schema: Option<String>,
  },
  /// 执行一段 SQL：走 `query` 或 `paging_query`。
  Sql {
    sql: String,
    /// 旧版工具栏的 limit 开关：`false` 时不套 `limit/offset`，并因此
    /// 拿不到总行数（`total` = 本页行数）。
    has_limit: bool,
  },
}

impl QuerySource {
  pub fn is_query(&self) -> bool {
    matches!(self, Self::Sql { .. })
  }
}

/// 表格视图状态。
#[derive(Debug, Clone)]
pub struct TableViewState {
  pub db_id: String,
  pub source: QuerySource,
  pub display_name: String,
  pub pagination: Pagination,
  /// 列头点击产生的排序（唯一会走到 SQL 的排序入口）。
  pub order_by: Option<OrderBy>,
  /// `where` 子句内容。工具栏上的手写 WHERE 输入框已移除，这里恒为空；
  /// 保留是因为 `query_table` 的调用契约需要它（也与会话恢复兼容）。
  pub where_sql: String,
  /// 手写 `order by` 的原文，优先级高于 [`Self::order_by`]。
  ///
  /// 手写输入框同样已移除，保留给 `effective_order_by` 与后续可能的外部入口。
  pub order_by_sql: String,
  pub data: Arc<TableData>,
  pub loading: bool,
  pub error: Option<String>,
  /// 是否按精度美化浮点。
  pub beautify: bool,
  pub precision: usize,
}

impl TableViewState {
  /// 表视图的状态。
  pub fn new_table(db_id: &str, table: &str, schema: Option<&str>, display_name: &str) -> Self {
    Self {
      db_id: db_id.to_string(),
      source: QuerySource::Table {
        table: table.to_string(),
        schema: schema.map(str::to_string),
      },
      display_name: display_name.to_string(),
      pagination: Pagination::default(),
      order_by: None,
      where_sql: String::new(),
      order_by_sql: String::new(),
      data: Arc::new(TableData::empty()),
      loading: false,
      error: None,
      beautify: true,
      precision: 4,
    }
  }

  /// 查询视图的状态。
  pub fn new_query(db_id: &str, sql: &str, has_limit: bool, display_name: &str) -> Self {
    let mut state = Self::new_table(db_id, "", None, display_name);
    state.source = QuerySource::Sql {
      sql: sql.to_string(),
      has_limit,
    };
    state
  }

  /// 旧名保留：P1 只有表视图。
  pub fn new(db_id: &str, table: &str, schema: Option<&str>, display_name: &str) -> Self {
    Self::new_table(db_id, table, schema, display_name)
  }

  /// 当前表（仅 `QuerySource::Table`）。
  #[allow(clippy::misnamed_getters)]
  pub fn table(&self) -> Option<&str> {
    match &self.source {
      QuerySource::Table { table, .. } => Some(table),
      QuerySource::Sql { .. } => None,
    }
  }

  pub fn schema(&self) -> Option<&str> {
    match &self.source {
      QuerySource::Table { schema, .. } => schema.as_deref(),
      QuerySource::Sql { .. } => None,
    }
  }

  /// 执行 SQL（仅 `QuerySource::Sql`）。
  pub fn sql(&self) -> Option<&str> {
    match &self.source {
      QuerySource::Sql { sql, .. } => Some(sql),
      QuerySource::Table { .. } => None,
    }
  }

  pub fn has_limit(&self) -> bool {
    match &self.source {
      QuerySource::Sql { has_limit, .. } => *has_limit,
      QuerySource::Table { .. } => true,
    }
  }

  /// 更新查询语句（结果子标签重跑时用）。
  pub fn set_sql(&mut self, sql: impl Into<String>) {
    if let QuerySource::Sql {
      sql: current,
      has_limit,
    } = &mut self.source
    {
      let _ = has_limit;
      *current = sql.into();
    }
  }

  /// 传给 `DbService::query_table` 的表名。
  ///
  /// 旧版在 `getParams` 里做同样的改写：文件名要包成 `read_csv_auto(...)`
  /// 之类的表函数，否则 SQL 会把路径当成标识符。
  pub fn table_expression(&self) -> String {
    let table = self.table().unwrap_or_default();
    let lower = table.to_lowercase();
    if lower.ends_with(".csv") {
      format!("read_csv_auto('{table}', union_by_name=true)")
    } else if lower.ends_with(".parquet") {
      format!("read_parquet('{table}', union_by_name=true)")
    } else if lower.ends_with(".xlsx") {
      format!("read_xlsx('{table}', all_varchar=true)")
    } else {
      table.to_string()
    }
  }

  /// 落到 SQL 上的 order by（列头点击与手写 order by 二选一，手写优先）。
  pub fn effective_order_by(&self) -> String {
    if !self.order_by_sql.trim().is_empty() {
      return self.order_by_sql.clone();
    }
    self
      .order_by
      .as_ref()
      .map(OrderBy::to_sql)
      .unwrap_or_default()
  }

  pub fn format_config(&self) -> crate::format::FormatConfig {
    crate::format::FormatConfig {
      precision: self.precision,
      beautify: self.beautify,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use arrow::array::{Int32Array, StringArray};
  use arrow::datatypes::{Field, Schema};

  fn sample_batch() -> RecordBatch {
    let schema = Arc::new(Schema::new(vec![
      Field::new("id", DataType::Int32, false),
      Field::new("name", DataType::Utf8, true),
    ]));
    RecordBatch::try_new(
      schema,
      vec![
        Arc::new(Int32Array::from(vec![1, 2, 3])),
        Arc::new(StringArray::from(vec![Some("a"), None, Some("c")])),
      ],
    )
    .unwrap()
  }

  fn sample_table() -> TableData {
    TableData {
      batch: sample_batch(),
      total: 3,
      sql: Some("select * from t".into()),
      elapsed_ms: 5,
    }
  }

  #[test]
  fn reads_columns_without_copying() {
    let table = sample_table();
    assert_eq!(table.row_count(), 3);
    assert_eq!(table.column_count(), 2);
    assert_eq!(table.column_name(0), Some("id"));
    assert_eq!(table.column_type(1), Some(&DataType::Utf8));
  }

  #[test]
  fn out_of_range_column_is_none() {
    let table = sample_table();
    assert!(table.column(99).is_none());
    assert!(table.column_name(99).is_none());
  }

  #[test]
  fn pagination_computes_pages_and_offset() {
    let mut p = Pagination::default();
    p.update_total(1200);
    assert_eq!(p.total_pages(), 3);
    p.set_page(2);
    assert_eq!(p.offset(), 500);
    assert_eq!(p.range(), (500, 1000));
  }

  #[test]
  fn pagination_clamps_page() {
    let mut p = Pagination::default();
    p.update_total(600);
    // 600 行 / 每页 500 → 2 页；请求第 9 页被夹到第 2 页。
    assert!(p.set_page(9));
    assert_eq!(p.page, 2);
    // 已在该页时再请求同一页，不算变化。
    assert!(!p.set_page(2));
    // 请求第 0 页被夹回第 1 页。
    assert!(p.set_page(0));
    assert_eq!(p.page, 1);
  }

  #[test]
  fn changing_per_page_resets_to_first_page() {
    let mut p = Pagination::default();
    p.update_total(5000);
    p.set_page(3);
    assert!(p.set_per_page(100));
    assert_eq!(p.page, 1);
  }

  #[test]
  fn shrinking_total_pulls_page_back() {
    let mut p = Pagination::default();
    p.update_total(5000);
    p.set_page(5);
    p.update_total(600);
    assert_eq!(p.page, 2);
  }

  #[test]
  fn order_by_cycles_three_states() {
    let asc = OrderBy::cycle(None, "id").unwrap();
    assert!(!asc.desc);
    let desc = OrderBy::cycle(Some(&asc), "id").unwrap();
    assert!(desc.desc);
    assert_eq!(OrderBy::cycle(Some(&desc), "id"), None);
  }

  #[test]
  fn order_by_quotes_unsafe_identifiers() {
    let order = OrderBy {
      column: "user name".into(),
      desc: true,
    };
    assert_eq!(order.to_sql(), "\"user name\" desc");
    assert_eq!(
      OrderBy {
        column: "id".into(),
        desc: false
      }
      .to_sql(),
      "id asc"
    );
  }

  #[test]
  fn table_expression_wraps_files() {
    let mut state = TableViewState::new("db", "/data/a.csv", None, "a.csv");
    assert!(state.table_expression().starts_with("read_csv_auto("));

    state.source = QuerySource::Table {
      table: "main.users".into(),
      schema: None,
    };
    assert_eq!(state.table_expression(), "main.users");
  }

  #[test]
  fn manual_order_by_wins_over_header_sort() {
    let mut state = TableViewState::new("db", "t", None, "t");
    state.order_by = Some(OrderBy {
      column: "id".into(),
      desc: false,
    });
    assert_eq!(state.effective_order_by(), "id asc");
    state.order_by_sql = "name desc".into();
    assert_eq!(state.effective_order_by(), "name desc");
  }

  #[test]
  fn selection_as_csv_uses_copy_text() {
    let table = sample_table();
    let csv = table.selection_as_csv(&[0, 1], &[0, 1]);
    assert_eq!(csv, "1,a\n2,\n");
  }

  #[test]
  fn empty_selection_is_empty_string() {
    let table = sample_table();
    assert_eq!(table.selection_as_csv(&[], &[0]), "");
  }
}
