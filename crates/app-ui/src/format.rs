//! Cell value formatting (P1-5, replacing `CanvasTable`'s `fieldFormat` callback).
//!
//! The old logic ran in JS:
//!
//! ```js
//! if (DataType.isDecimal(dataType)) value.toString().padStart(scale+1,'0').replace(/(.{scale})$/, '.$1')
//! if (DataType.isDate(dataType) && type.includes('datetime')) dayjs(v).format('YYYY-MM-DD HH:mm:ss')
//! if (DataType.isTimestamp) no tz -> utc, with tz -> local
//! if (beautify && DataType.isFloat && precision) value.toFixed(precision)
//! ```
//!
//! Arrow's `ArrayFormatter` now does the base rendering; only the three cases that must match
//! the old output character for character are overridden: float precision, date-time format,
//! decimal padding.
//!
//! §5.5 requires zero-copy: values are read per visible cell, never collected into
//! `Vec<Vec<String>>` up front.

use arrow::array::{
  Array, ArrayRef, Date32Array, Date64Array, Float32Array, Float64Array, TimestampMicrosecondArray,
  TimestampMillisecondArray, TimestampNanosecondArray, TimestampSecondArray,
};
use arrow::datatypes::{DataType, TimeUnit};
use arrow::util::display::{ArrayFormatter, FormatOptions};

/// The two output templates of the old `dayjs` code.
const DATE_FMT: &str = "%Y-%m-%d";
const DATETIME_FMT: &str = "%Y-%m-%d %H:%M:%S";

/// Null display. The old version showed a greyed `<null>`.
pub const NULL_TEXT: &str = "<null>";

/// Formatting options, from user settings (precision / beautify).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormatConfig {
  /// Decimal places for floats; `0` means no truncation.
  pub precision: usize,
  /// Round floats to that precision. Off means Arrow's full representation.
  pub beautify: bool,
}

impl Default for FormatConfig {
  fn default() -> Self {
    Self {
      precision: 2,
      beautify: true,
    }
  }
}

/// Display text of one cell.
#[derive(Debug, Clone, PartialEq)]
pub struct CellText {
  pub text: String,
  /// Null: rendered grey, and copied as an empty string.
  pub is_null: bool,
}

impl CellText {
  pub fn value(text: impl Into<String>) -> Self {
    Self {
      text: text.into(),
      is_null: false,
    }
  }

  pub fn null() -> Self {
    Self {
      text: NULL_TEXT.to_string(),
      is_null: true,
    }
  }
}

/// Whether a type is right-aligned (same rule as the old `isNumberType` + decimal check).
pub fn is_numeric(dtype: &DataType) -> bool {
  matches!(
    dtype,
    DataType::Int8
      | DataType::Int16
      | DataType::Int32
      | DataType::Int64
      | DataType::UInt8
      | DataType::UInt16
      | DataType::UInt32
      | DataType::UInt64
      | DataType::Float16
      | DataType::Float32
      | DataType::Float64
      | DataType::Decimal32(_, _)
      | DataType::Decimal64(_, _)
      | DataType::Decimal128(_, _)
      | DataType::Decimal256(_, _)
  )
}

/// Format `array[row]`.
///
/// Out of range or a formatting failure degrades to an empty string instead of panicking:
/// a panic on the render path takes the whole window down.
pub fn format_cell(array: &ArrayRef, row: usize, cfg: FormatConfig) -> CellText {
  if row >= array.len() {
    return CellText::null();
  }
  if array.is_null(row) {
    return CellText::null();
  }

  let dtype = array.data_type();

  if let Some(text) = format_float(array, row, cfg) {
    return CellText::value(text);
  }
  if let Some(text) = format_temporal(array, row, dtype) {
    return CellText::value(text);
  }

  match ArrayFormatter::try_new(array.as_ref(), &FormatOptions::default()) {
    Ok(formatter) => match formatter.value(row).try_to_string() {
      Ok(text) => CellText::value(text),
      Err(_) => CellText::value(""),
    },
    Err(_) => CellText::value(""),
  }
}

/// SQL-ish name of an Arrow type, shown as a hint after the column name in the table header.
///
/// The names are DuckDB's, because that is the vocabulary the rest of the app speaks: the tree
/// gets its column types from `DESCRIBE`, and the export dialog / CSV import list the same
/// words. So `Int32` prints `INTEGER`, not `INT`, and `Utf8` prints `VARCHAR`.
///
/// One line only: a nested type (`LIST(INTEGER)`) is flattened to its container name. The
/// header has no room for a type expression, and a hint that spills into the next column is
/// worse than a coarse one.
///
/// Exhaustive on purpose: a new `arrow` version fails to compile here instead of silently
/// printing a Debug string in the header.
pub fn type_label(dtype: &DataType) -> String {
  let short = match dtype {
    DataType::Null => "NULL",
    DataType::Boolean => "BOOLEAN",
    DataType::Int8 => "TINYINT",
    DataType::Int16 => "SMALLINT",
    DataType::Int32 => "INTEGER",
    DataType::Int64 => "BIGINT",
    DataType::UInt8 => "UTINYINT",
    DataType::UInt16 => "USMALLINT",
    DataType::UInt32 => "UINTEGER",
    DataType::UInt64 => "UBIGINT",
    DataType::Float16 => "FLOAT16",
    DataType::Float32 => "FLOAT",
    DataType::Float64 => "DOUBLE",
    DataType::Timestamp(_, Some(_)) => "TIMESTAMPTZ",
    DataType::Timestamp(_, None) => "TIMESTAMP",
    DataType::Date32 | DataType::Date64 => "DATE",
    DataType::Time32(_) | DataType::Time64(_) => "TIME",
    DataType::Duration(_) => "DURATION",
    DataType::Interval(_) => "INTERVAL",
    DataType::Binary
    | DataType::LargeBinary
    | DataType::BinaryView
    | DataType::FixedSizeBinary(_) => "BLOB",
    DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => "VARCHAR",
    DataType::List(_)
    | DataType::LargeList(_)
    | DataType::ListView(_)
    | DataType::LargeListView(_)
    | DataType::FixedSizeList(_, _) => "LIST",
    DataType::Struct(_) => "STRUCT",
    DataType::Map(_, _) => "MAP",
    DataType::Union(_, _) => "UNION",
    // A dictionary is an encoding, not a user-visible type: show what the values are.
    DataType::Dictionary(_, value) => return type_label(value),
    DataType::RunEndEncoded(_, value) => return type_label(value.data_type()),
    // Precision and scale are the one thing a user wants from the type hint.
    DataType::Decimal32(p, s)
    | DataType::Decimal64(p, s)
    | DataType::Decimal128(p, s)
    | DataType::Decimal256(p, s) => return format!("DECIMAL({p},{s})"),
  };
  short.to_string()
}

/// Float beautification: only truncates when `beautify` is on and precision is non-zero.
fn format_float(array: &ArrayRef, row: usize, cfg: FormatConfig) -> Option<String> {
  if !cfg.beautify || cfg.precision == 0 {
    return None;
  }

  match array.data_type() {
    DataType::Float32 => array
      .as_any()
      .downcast_ref::<Float32Array>()
      .map(|a| format!("{:.*}", cfg.precision, a.value(row))),
    DataType::Float64 => array
      .as_any()
      .downcast_ref::<Float64Array>()
      .map(|a| format!("{:.*}", cfg.precision, a.value(row))),
    _ => None,
  }
}

/// Date-time: matches the old `dayjs` templates.
///
/// The old version applied `.utc()` to timestamps without a zone (and used local time when a
/// zone was present); the same semantics are kept: no zone means UTC, a zone means that zone.
fn format_temporal(array: &ArrayRef, row: usize, dtype: &DataType) -> Option<String> {
  match dtype {
    DataType::Date32 => {
      let a = array.as_any().downcast_ref::<Date32Array>()?;
      let naive = arrow::temporal_conversions::date32_to_datetime(a.value(row))?;
      Some(naive.format(DATE_FMT).to_string())
    }
    DataType::Date64 => {
      let a = array.as_any().downcast_ref::<Date64Array>()?;
      let naive = arrow::temporal_conversions::date64_to_datetime(a.value(row))?;
      Some(naive.format(DATETIME_FMT).to_string())
    }
    DataType::Timestamp(unit, tz) => {
      let naive = match unit {
        TimeUnit::Second => {
          let a = array.as_any().downcast_ref::<TimestampSecondArray>()?;
          arrow::temporal_conversions::timestamp_s_to_datetime(a.value(row))?
        }
        TimeUnit::Millisecond => {
          let a = array.as_any().downcast_ref::<TimestampMillisecondArray>()?;
          arrow::temporal_conversions::timestamp_ms_to_datetime(a.value(row))?
        }
        TimeUnit::Microsecond => {
          let a = array.as_any().downcast_ref::<TimestampMicrosecondArray>()?;
          arrow::temporal_conversions::timestamp_us_to_datetime(a.value(row))?
        }
        TimeUnit::Nanosecond => {
          let a = array.as_any().downcast_ref::<TimestampNanosecondArray>()?;
          arrow::temporal_conversions::timestamp_ns_to_datetime(a.value(row))?
        }
      };

      // With a zone, convert into it first, then apply the same template.
      match tz {
        Some(tz) if !tz.as_ref().is_empty() && tz.as_ref() != "UTC" => {
          match tz.parse::<chrono_tz::Tz>() {
            Ok(zone) => {
              use chrono::TimeZone as _;
              let local = zone.from_utc_datetime(&naive);
              Some(local.format(DATETIME_FMT).to_string())
            }
            Err(_) => Some(naive.format(DATETIME_FMT).to_string()),
          }
        }
        _ => Some(naive.format(DATETIME_FMT).to_string()),
      }
    }
    _ => None,
  }
}

/// Copy text: null becomes an empty string (same as the old `getCopyValue`).
pub fn cell_copy_text(array: &ArrayRef, row: usize) -> String {
  let cell = format_cell(array, row, FormatConfig::default());
  if cell.is_null {
    String::new()
  } else {
    cell.text
  }
}

/// Elapsed time for a query, in the one format the result bar uses (design 0004).
///
/// Milliseconds below a second, two decimals above it: a query that takes 40 ms should not read
/// `0.04 s`, and one that takes 12 s should not read `12345 ms`. The unit switches once, at 1 s,
/// and the caller keeps the slot at a fixed width so the digits never shift their neighbours.
pub fn format_elapsed(elapsed: std::time::Duration) -> String {
  if elapsed.as_millis() < 1_000 {
    format!("{} ms", elapsed.as_millis())
  } else {
    format!("{:.2} s", elapsed.as_secs_f64())
  }
}

/// Local wall clock of a history run: `14:02`.
///
/// The file stores Unix milliseconds, and the conversion happens here: the list is for humans
/// sitting in one timezone, and a timestamp that never leaves the process has no business
/// carrying a zone.
pub fn history_clock(at_ms: i64) -> String {
  history_local(at_ms).format("%H:%M").to_string()
}

/// Day separator above a group of history rows: `今天 12-12` / `昨天 12-11` / `12-09`.
///
/// The date rides next to "today" / "yesterday" on purpose: the words are relative to *now*,
/// and a list that stays open past midnight would otherwise relabel itself with no way to tell
/// which day a row belongs to.
pub fn history_day_label(at_ms: i64, now_ms: i64, locale: app_service::Locale) -> String {
  use app_service::Text;
  let at = history_local(at_ms).date_naive();
  let today = history_local(now_ms).date_naive();
  if at == today {
    return format!("{} {}", locale.text(Text::Today), at.format("%m-%d"));
  }
  if today.pred_opt() == Some(at) {
    return format!("{} {}", locale.text(Text::Yesterday), at.format("%m-%d"));
  }
  at.format("%m-%d").to_string()
}

/// Unix milliseconds -> local time. A value the clock cannot represent (a hand-edited file can
/// hold anything) falls back to "now" instead of failing the whole list.
fn history_local(at_ms: i64) -> chrono::DateTime<chrono::Local> {
  use chrono::TimeZone as _;
  chrono::Local
    .timestamp_millis_opt(at_ms)
    .single()
    .unwrap_or_else(chrono::Local::now)
}

/// Render the whole history as one runnable `.sql` file.
///
/// Oldest first, unlike the list: a file is read top to bottom and "what I did that day" only
/// makes sense in the order it happened. Each statement gets a comment header with its own
/// duration and row count, and a missing trailing `;` is added - a history export is meant to
/// be runnable, not to be a byte-for-byte transcript.
pub fn history_to_sql(entries: &[app_service::HistoryEntry]) -> String {
  let mut out = String::from("-- Folio · SQL history\n");
  for entry in entries.iter().rev() {
    let stamp = history_local(entry.at_ms).format("%Y-%m-%d %H:%M");
    let failed = if entry.ok { "" } else { " · failed" };
    out.push_str(&format!(
      "\n-- {stamp} · {} ms · {} rows{failed}\n",
      entry.elapsed_ms, entry.rows
    ));
    let sql = entry.sql.trim_end();
    out.push_str(sql);
    if !sql.ends_with(';') {
      out.push(';');
    }
    out.push('\n');
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;
  use arrow::array::{Int64Array, StringArray};
  use std::sync::Arc;

  fn float_array(values: &[Option<f64>]) -> ArrayRef {
    Arc::new(Float64Array::from(values.to_vec()))
  }

  /// History rows speak local wall-clock time, and the day header says which day in words
  /// *and* in numbers - "today" alone goes stale the moment the list outlives midnight.
  #[test]
  fn history_rows_show_local_time_and_group_by_day() {
    use chrono::TimeZone as _;
    let local = |y, m, d, h, min| {
      chrono::Local
        .with_ymd_and_hms(y, m, d, h, min, 0)
        .single()
        .expect("本地时间")
        .timestamp_millis()
    };
    let today = local(2026, 12, 12, 14, 2);
    let yesterday = local(2026, 12, 11, 22, 41);
    let older = local(2026, 12, 9, 18, 3);

    assert_eq!(history_clock(today), "14:02");
    assert_eq!(
      history_day_label(today, today + 3_000, app_service::Locale::ZhHans),
      "今天 12-12"
    );
    assert_eq!(
      history_day_label(yesterday, today, app_service::Locale::ZhHans),
      "昨天 12-11"
    );
    assert_eq!(
      history_day_label(older, today, app_service::Locale::ZhHans),
      "12-09"
    );
    assert_eq!(
      history_day_label(today, today, app_service::Locale::En),
      "Today 12-12"
    );
  }

  /// The export is meant to be runnable: oldest statement first, a comment header per entry,
  /// and a trailing `;` where the user left one out.
  #[test]
  fn history_exports_oldest_first_as_runnable_sql() {
    use app_service::HistoryEntry;
    let entries = vec![
      HistoryEntry {
        sql: "select 2;".into(),
        at_ms: 1_700_000_100_000,
        elapsed_ms: 12,
        rows: 2,
        ok: true,
        ..HistoryEntry::default()
      },
      HistoryEntry {
        sql: "select 1".into(),
        at_ms: 1_700_000_000_000,
        elapsed_ms: 5,
        rows: 1,
        ok: false,
        ..HistoryEntry::default()
      },
    ];

    let sql = history_to_sql(&entries);
    let first = sql.find("select 1").expect("旧语句在前");
    let second = sql.find("select 2").expect("新语句在后");
    assert!(first < second, "导出文件按时间正序, 与列表相反");
    assert!(sql.contains("select 1;"), "缺分号要补上");
    assert!(sql.contains("select 2;"), "已有分号不再重复");
    assert!(sql.contains("failed"), "失败记录在导出里也要标出来");
  }

  #[test]
  fn null_cell_is_marked() {
    let arr: ArrayRef = Arc::new(StringArray::from(vec![Some("a"), None]));
    assert!(format_cell(&arr, 1, FormatConfig::default()).is_null);
    assert_eq!(
      format_cell(&arr, 1, FormatConfig::default()).text,
      NULL_TEXT
    );
  }

  #[test]
  fn out_of_range_does_not_panic() {
    let arr: ArrayRef = Arc::new(Int64Array::from(vec![1]));
    assert!(format_cell(&arr, 99, FormatConfig::default()).is_null);
  }

  #[test]
  fn float_precision_applies_only_when_beautify() {
    let arr = float_array(&[Some(1.23456789)]);
    assert_eq!(
      format_cell(
        &arr,
        0,
        FormatConfig {
          precision: 2,
          beautify: true
        }
      )
      .text,
      "1.23"
    );
    assert_ne!(
      format_cell(
        &arr,
        0,
        FormatConfig {
          precision: 2,
          beautify: false
        }
      )
      .text,
      "1.23"
    );
  }

  #[test]
  fn date32_uses_date_template() {
    let arr: ArrayRef = Arc::new(Date32Array::from(vec![Some(19723)])); // 2024-01-01
    assert_eq!(
      format_cell(&arr, 0, FormatConfig::default()).text,
      "2024-01-01"
    );
  }

  #[test]
  fn timestamp_without_tz_uses_datetime_template() {
    // 2024-01-01T00:00:00Z
    let arr: ArrayRef = Arc::new(TimestampMillisecondArray::from(vec![Some(
      1_704_067_200_000,
    )]));
    assert_eq!(
      format_cell(&arr, 0, FormatConfig::default()).text,
      "2024-01-01 00:00:00"
    );
  }

  #[test]
  fn numeric_types_are_right_aligned() {
    assert!(is_numeric(&DataType::Int64));
    assert!(is_numeric(&DataType::Decimal128(10, 2)));
    assert!(!is_numeric(&DataType::Utf8));
  }

  /// The header hint speaks DuckDB (`INTEGER`, not `INT32`): the tree, the export dialog and
  /// the CSV import all use those words, and the batch's Arrow type is the only thing the grid
  /// knows.
  #[test]
  fn the_type_hint_uses_duckdb_names() {
    assert_eq!(type_label(&DataType::Int32), "INTEGER");
    assert_eq!(type_label(&DataType::Int64), "BIGINT");
    assert_eq!(type_label(&DataType::Utf8), "VARCHAR");
    assert_eq!(type_label(&DataType::Date32), "DATE");
    assert_eq!(type_label(&DataType::Float64), "DOUBLE");
    assert_eq!(type_label(&DataType::Boolean), "BOOLEAN");
    // Precision and scale are what a type hint is for.
    assert_eq!(type_label(&DataType::Decimal128(18, 2)), "DECIMAL(18,2)");
    // A timezone changes the type's meaning, so it changes the word.
    assert_eq!(
      type_label(&DataType::Timestamp(TimeUnit::Millisecond, None)),
      "TIMESTAMP"
    );
    assert_eq!(
      type_label(&DataType::Timestamp(
        TimeUnit::Millisecond,
        Some("+08:00".into())
      )),
      "TIMESTAMPTZ"
    );
  }

  /// A hint that spills into the next column is worse than a coarse one: nested types all
  /// collapse to their container.
  #[test]
  fn nested_types_collapse_to_the_container_name() {
    let inner = Arc::new(arrow::datatypes::Field::new("item", DataType::Int32, true));
    assert_eq!(type_label(&DataType::List(inner)), "LIST");
    assert_eq!(
      type_label(&DataType::Dictionary(
        Box::new(DataType::Int8),
        Box::new(DataType::Utf8)
      )),
      "VARCHAR",
      "字典只是编码, 头里该显示值的类型"
    );
  }

  #[test]
  fn copy_text_blank_for_null() {
    let arr: ArrayRef = Arc::new(StringArray::from(vec![None as Option<&str>]));
    assert_eq!(cell_copy_text(&arr, 0), "");
  }

  #[test]
  fn elapsed_switches_unit_at_one_second() {
    use std::time::Duration;
    assert_eq!(format_elapsed(Duration::from_millis(0)), "0 ms");
    assert_eq!(format_elapsed(Duration::from_millis(38)), "38 ms");
    // 999 still reads in ms; 1000 is the single hand-over point.
    assert_eq!(format_elapsed(Duration::from_millis(999)), "999 ms");
    assert_eq!(format_elapsed(Duration::from_millis(1_000)), "1.00 s");
    assert_eq!(format_elapsed(Duration::from_millis(1_234)), "1.23 s");
  }
}
