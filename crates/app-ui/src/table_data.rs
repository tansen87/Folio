//! Table data model (P1-5 / P1-6): `RecordBatch` plus paging/sort state.
//!
//! Key constraint (§8.3): **never pre-convert the whole `RecordBatch` into `Vec<Vec<String>>`**.
//! 100k rows × 12 columns is 1.2M `String`s; the allocation alone turns scrolling into a
//! slideshow. Only `Arc<RecordBatch>` is kept and visible cells are read on demand.
//!
//! Cell text is computed in [`crate::format`]; this module only tracks which row is which, so
//! it unit-tests without `gpui`.

use std::sync::Arc;

use app_service::QueryResult;
use arrow::array::ArrayRef;
use arrow::datatypes::{DataType, SchemaRef};
use arrow::record_batch::RecordBatch;

/// Sort state, mirroring the old `OrderByType { name, desc }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBy {
  pub column: String,
  pub desc: bool,
}

impl OrderBy {
  /// Render as the body of an `order by` clause (keyword excluded).
  pub fn to_sql(&self) -> String {
    let direction = if self.desc { "desc" } else { "asc" };
    format!("{} {direction}", quote_ident(&self.column))
  }

  /// Three-state cycle on header click: default -> ascending -> descending -> default.
  ///
  /// Matches the order of Kit `DataTable`'s `ColumnSort` so the two cannot drift apart.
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

/// Quote an identifier. DuckDB uses double quotes; names with spaces or keywords must be
/// quoted or `order by` fails to parse.
fn quote_ident(name: &str) -> String {
  if name.chars().all(|c| c.is_alphanumeric() || c == '_')
    && name.chars().next().is_some_and(|c| !c.is_ascii_digit())
  {
    name.to_string()
  } else {
    format!("\"{}\"", name.replace('"', "\"\""))
  }
}

/// One page of data plus paging bookkeeping.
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

  /// Column by index. Out of range is `None`, never a panic - a panic here kills the window.
  pub fn column(&self, index: usize) -> Option<&ArrayRef> {
    self.batch.columns().get(index)
  }

  /// Column name. Returns a reference into `self`: `RecordBatch::schema()` hands out a shared
  /// `Arc<Schema>` whose temporary does not outlive the call, so the schema is borrowed from
  /// `self` first.
  pub fn column_name(&self, index: usize) -> Option<&str> {
    self
      .batch
      .schema_ref()
      .fields()
      .get(index)
      .map(|field| field.name().as_str())
  }

  /// Column type.
  pub fn column_type(&self, index: usize) -> Option<&DataType> {
    self
      .batch
      .schema_ref()
      .fields()
      .get(index)
      .map(|field| field.data_type())
  }

  /// Copy the selection as CSV (the "Copy as CSV" item and Ctrl-C).
  ///
  /// `rows` / `cols` are inclusive index ranges; either one empty yields an empty string.
  /// Fields containing a comma, a quote or a line break are quoted the RFC 4180 way, so
  /// `Amber, Cook` stays one field instead of splitting the row into two columns.
  ///
  /// `include_header` leads with the column names, which is what a selected *column* or the
  /// whole page means (`GridSelection::header`): the header cell is part of that block, so the
  /// pasted block has to carry its field names or the user gets a column of numbers with no
  /// idea what they are.
  pub fn selection_as_csv(&self, rows: &[usize], cols: &[usize], include_header: bool) -> String {
    if rows.is_empty() || cols.is_empty() {
      return String::new();
    }

    let mut out = String::new();
    if include_header {
      let mut first = true;
      for &col in cols {
        if !first {
          out.push(',');
        }
        first = false;
        push_csv_field(&mut out, self.column_name(col).unwrap_or_default());
      }
      out.push('\n');
    }

    for &row in rows {
      let mut first = true;
      for &col in cols {
        if !first {
          out.push(',');
        }
        first = false;
        if let Some(array) = self.column(col) {
          push_csv_field(&mut out, &crate::format::cell_copy_text(array, row));
        }
      }
      out.push('\n');
    }
    out
  }
}

/// Append one CSV field, quoting it only when the value would otherwise break the row.
fn push_csv_field(out: &mut String, value: &str) {
  if !value.contains([',', '"', '\n', '\r']) {
    out.push_str(value);
    return;
  }
  out.push('"');
  out.push_str(&value.replace('"', "\"\""));
  out.push('"');
}

/// Paging bookkeeping. Pages start at 1, matching the old `pagination` component.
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
      // The old `perPage` default was 500.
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

  /// Go to a page, clamped into range. Returns whether it actually changed.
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
    // A larger page size can push the current page out of range; page 1 is the least disorienting.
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

  /// Row range of the current page (for status-bar text like "rows X-Y").
  pub fn range(&self) -> (usize, usize) {
    let start = self.offset();
    let end = (start + self.per_page).min(self.total);
    (start, end)
  }
}

/// Where the data comes from. Decides which service method `refresh()` calls.
///
/// Before the port, `TableView` and `QueryView` each implemented their own paging and toolbar;
/// they were identical apart from how the parameters were assembled. That difference is an
/// enum now, shared by the table, toolbar, export button and (formerly) the value viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuerySource {
  /// Open a table: goes through `query_table`; `where` / `order by` are edited in the toolbar.
  Table {
    /// Table name or table-function expression (csv / parquet become `read_csv_auto(...)`).
    table: String,
    schema: Option<String>,
  },
  /// Run a SQL statement: goes through `query` or `paging_query`.
  Sql {
    sql: String,
    /// The old toolbar's limit switch: `false` skips `limit/offset` and therefore has no
    /// total row count (`total` is just this page).
    has_limit: bool,
  },
}

impl QuerySource {
  pub fn is_query(&self) -> bool {
    matches!(self, Self::Sql { .. })
  }
}

/// Table view state.
#[derive(Debug, Clone)]
pub struct TableViewState {
  pub db_id: String,
  pub source: QuerySource,
  pub display_name: String,
  pub pagination: Pagination,
  /// Sort produced by header clicks (the only sort that reaches SQL).
  pub order_by: Option<OrderBy>,
  /// Contents of the `where` clause. The hand-written WHERE input is gone, so this stays empty;
  /// it is kept because `query_table` takes it (and for session-restore compatibility).
  pub where_sql: String,
  /// Raw hand-written `order by`, taking precedence over [`Self::order_by`].
  ///
  /// The input box is gone too; kept for `effective_order_by` and any future external entry point.
  pub order_by_sql: String,
  pub data: Arc<TableData>,
  pub loading: bool,
  pub error: Option<crate::failure::QueryFailure>,
  /// Whether floats are rounded to the configured precision.
  pub beautify: bool,
  pub precision: usize,
}

impl TableViewState {
  /// State of a table view.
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
      precision: 2,
    }
  }

  /// State of a query view.
  pub fn new_query(db_id: &str, sql: &str, has_limit: bool, display_name: &str) -> Self {
    let mut state = Self::new_table(db_id, "", None, display_name);
    state.source = QuerySource::Sql {
      sql: sql.to_string(),
      has_limit,
    };
    state
  }

  /// Kept for the old name: P1 only had table views.
  pub fn new(db_id: &str, table: &str, schema: Option<&str>, display_name: &str) -> Self {
    Self::new_table(db_id, table, schema, display_name)
  }

  /// The current table (only for `QuerySource::Table`).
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

  /// The SQL text (only for `QuerySource::Sql`).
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

  /// Replace the SQL statement (used when a result tab is re-run).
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

  /// Table name passed to `DbService::query_table`.
  ///
  /// The old `getParams` rewrote the same way: file names must be wrapped in a table function
  /// such as `read_csv_auto(...)`, otherwise SQL reads the path as an identifier.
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

  /// The order by that reaches SQL (header sort vs hand-written; hand-written wins).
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

  /// The float setting as one value: `Some(digits)` rounds to that many decimals, `None` shows
  /// the raw value. Rounding and the digit count are two fields because the old toolbar had a
  /// switch *and* a number; the menu presents them as one choice.
  pub fn float_precision(&self) -> Option<usize> {
    self.beautify.then_some(self.precision)
  }

  /// Apply one float choice. `None` keeps the last digit count but stops rounding, so switching
  /// back to a number of decimals does not silently reset it. Returns whether the setting
  /// changed.
  pub fn set_float_precision(&mut self, precision: Option<usize>) -> bool {
    let (beautify, digits) = match precision {
      Some(digits) => (true, digits),
      None => (false, self.precision),
    };
    let changed = self.beautify != beautify || self.precision != digits;
    self.beautify = beautify;
    self.precision = digits;
    changed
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
    // 600 rows / 500 per page -> 2 pages; asking for page 9 clamps to page 2.
    assert!(p.set_page(9));
    assert_eq!(p.page, 2);
    // Asking for the page we are already on is not a change.
    assert!(!p.set_page(2));
    // Page 0 clamps back to page 1.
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
    let csv = table.selection_as_csv(&[0, 1], &[0, 1], false);
    assert_eq!(csv, "1,a\n2,\n");
  }

  /// A block that includes the header band leads with the column names, quoted like any other
  /// field: pasting a column of numbers with no idea what they are is the bug this fixed.
  #[test]
  fn a_header_selection_leads_with_the_column_names() {
    let table = sample_table();
    assert_eq!(
      table.selection_as_csv(&[0], &[0, 1], true),
      "id,name
1,a
",
      "整列选中要带上列名"
    );

    // A name with a comma goes through the same RFC 4180 quoting as the values, or the header
    // line would split into two columns and shift every value one to the right.
    let schema = Arc::new(Schema::new(vec![Field::new("a,b", DataType::Utf8, true)]));
    let batch = RecordBatch::try_new(schema, vec![Arc::new(StringArray::from(vec!["x"]))])
      .expect("构建测试批次");
    let odd = TableData {
      batch,
      total: 1,
      sql: None,
      elapsed_ms: 0,
    };
    assert_eq!(
      odd.selection_as_csv(&[0], &[0], true),
      "\"a,b\"
x
"
    );
  }

  /// A value with a comma must not become two columns: Ctrl-C copies whatever the user
  /// selected, and `Amber, Cook` is a common shape in real data.
  #[test]
  fn csv_quotes_fields_that_would_break_the_row() {
    let schema = Arc::new(Schema::new(vec![Field::new("name", DataType::Utf8, true)]));
    let batch = RecordBatch::try_new(
      schema,
      vec![Arc::new(StringArray::from(vec![
        "Amber, Cook",
        "a\"b",
        "line\nbreak",
        "plain",
      ]))],
    )
    .expect("构建测试批次");
    let table = TableData {
      batch,
      total: 4,
      sql: None,
      elapsed_ms: 0,
    };

    assert_eq!(
      table.selection_as_csv(&[0, 1, 2, 3], &[0], false),
      "\"Amber, Cook\"\n\"a\"\"b\"\n\"line\nbreak\"\nplain\n"
    );
  }

  #[test]
  fn empty_selection_is_empty_string() {
    let table = sample_table();
    assert_eq!(table.selection_as_csv(&[], &[0], true), "");
  }

  /// The result-bar menu offers one float choice; these two fields carry it.
  #[test]
  fn float_precision_is_one_choice() {
    let mut state = TableViewState::new_table("db", "t", None, "t");
    assert_eq!(state.float_precision(), Some(2), "默认 2 位小数");
    assert_eq!(state.format_config().precision, 2);

    assert!(
      !state.set_float_precision(Some(2)),
      "默认档重复点击不算变化"
    );
    assert!(state.set_float_precision(Some(6)));
    assert_eq!(state.float_precision(), Some(6));
    assert!(state.format_config().beautify);

    // 关掉截断后仍记住位数: 再选回 6 位时不会被悄悄重置成默认值.
    assert!(state.set_float_precision(None));
    assert_eq!(state.float_precision(), None);
    assert!(!state.format_config().beautify);
    assert_eq!(state.precision, 6);

    assert!(!state.set_float_precision(None), "同一档重复点击不算变化");
    assert!(state.set_float_precision(Some(6)));
    assert_eq!(state.float_precision(), Some(6));
  }
}
