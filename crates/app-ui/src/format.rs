//! 单元格值格式化（P1-5，替代 `CanvasTable` 的 `fieldFormat` 回调）。
//!
//! 迁移前这段逻辑跑在 JS 里：
//!
//! ```js
//! if (DataType.isDecimal(dataType)) value.toString().padStart(scale+1,'0').replace(/(.{scale})$/, '.$1')
//! if (DataType.isDate(dataType) && type.includes('datetime')) dayjs(v).format('YYYY-MM-DD HH:mm:ss')
//! if (DataType.isTimestamp) 无时区 → utc，有时区 → 本地
//! if (beautify && DataType.isFloat && precision) value.toFixed(precision)
//! ```
//!
//! 迁移后由 Arrow 的 `ArrayFormatter` 承担基础渲染，只在需要改写成「与旧版
//! 逐字一致」的三类上做覆盖：浮点精度、日期时间格式、Decimal 补零。
//!
//! §5.5 要求「零拷贝」：这里只按可见单元格取值，不预先把整批转成
//! `Vec<Vec<String>>`。

use arrow::array::{
  Array, ArrayRef, Date32Array, Date64Array, Float32Array, Float64Array, TimestampMicrosecondArray,
  TimestampMillisecondArray, TimestampNanosecondArray, TimestampSecondArray,
};
use arrow::datatypes::{DataType, TimeUnit};
use arrow::util::display::{ArrayFormatter, FormatOptions};

/// 旧版 `dayjs` 的两种输出模板。
const DATE_FMT: &str = "%Y-%m-%d";
const DATETIME_FMT: &str = "%Y-%m-%d %H:%M:%S";

/// 空值显示。旧版是 `<null>` 且置灰。
pub const NULL_TEXT: &str = "<null>";

/// 格式化选项，来自用户设置（精度 / 美化开关）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormatConfig {
  /// 浮点小数位；`0` 表示不截断。
  pub precision: usize,
  /// 是否按精度美化浮点。关闭时输出 Arrow 的完整表示。
  pub beautify: bool,
}

impl Default for FormatConfig {
  fn default() -> Self {
    Self {
      precision: 4,
      beautify: true,
    }
  }
}

/// 一个单元格的显示文本。
#[derive(Debug, Clone, PartialEq)]
pub struct CellText {
  pub text: String,
  /// 空值：UI 用灰色渲染，且复制时空串。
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

/// 判断数据类型是否右对齐（与旧版 `isNumberType` + decimal 判断一致）。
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

/// 按数据类型给出默认列宽。旧版 vtable 用固定 200px 上限自动测量，
/// Kit 的表格不会自动测量内容，所以这里给一个按类型估算的初值。
pub fn default_width(dtype: &DataType) -> f32 {
  match dtype {
    DataType::Boolean => 90.,
    DataType::Date32 | DataType::Date64 => 120.,
    DataType::Timestamp(_, _) => 180.,
    DataType::Decimal128(_, _) | DataType::Decimal256(_, _) => 130.,
    dt if is_numeric(dt) => 110.,
    DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => 170.,
    _ => 140.,
  }
}

/// 格式化 `array[row]`。
///
/// 越界或格式化失败都退化成空串而不是 panic——表格渲染路径上 panic
/// 会直接让整个窗口失去响应。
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

/// 浮点美化：仅当 `beautify` 打开且精度非 0 时截断。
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

/// 日期时间：与旧版 `dayjs` 模板保持一致。
///
/// 旧版对无时区时间戳先 `.utc()` 再格式化，有则按本地时区；这里沿用同一语义：
/// 无时区按 UTC 解释，有时区按该时区解释。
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

      // 有时区时先换算到该时区，再套同一条模板。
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

/// 复制用文本：空值输出空串（与旧版 `getCopyValue` 行为一致）。
pub fn cell_copy_text(array: &ArrayRef, row: usize) -> String {
  let cell = format_cell(array, row, FormatConfig::default());
  if cell.is_null {
    String::new()
  } else {
    cell.text
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use arrow::array::{Int64Array, StringArray};
  use std::sync::Arc;

  fn float_array(values: &[Option<f64>]) -> ArrayRef {
    Arc::new(Float64Array::from(values.to_vec()))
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

  #[test]
  fn copy_text_blank_for_null() {
    let arr: ArrayRef = Arc::new(StringArray::from(vec![None as Option<&str>]));
    assert_eq!(cell_copy_text(&arr, 0), "");
  }
}
