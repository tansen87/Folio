use std::fs::File;

use anyhow::{Result, anyhow};
use arrow::array::BooleanArray;
use arrow::csv::WriterBuilder;
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use arrow::util::display::FormatOptions;
use parquet::basic::{Compression, ZstdLevel};
use parquet::{arrow::ArrowWriter, file::properties::WriterProperties};
use rust_xlsxwriter::Workbook;

pub fn write_csv(file: &str, batch: &RecordBatch, separator: Option<&str>) -> Result<()> {
  let file = File::create(file)?;
  let delimiter = separator.unwrap_or("|").as_bytes()[0];
  let builder = WriterBuilder::new()
    .with_header(true)
    .with_delimiter(delimiter);
  let mut writer = builder.build(file);
  writer.write(batch)?;
  Ok(())
}

pub fn write_parquet(file: &str, batch: &RecordBatch) -> Result<()> {
  let file = File::create(file)?;
  let props = WriterProperties::builder()
    .set_compression(Compression::ZSTD(ZstdLevel::try_new(22)?))
    .build();
  let mut writer = ArrowWriter::try_new(file, batch.schema(), Some(props))?;
  writer.write(batch)?;
  writer.close()?;
  Ok(())
}

pub fn write_xlsx(file: &str, batch: &RecordBatch) -> Result<()> {
  let mut workbook = Workbook::new();
  let worksheet = workbook.add_worksheet();
  let schema = batch.schema();

  for (col_idx, (field, column_array)) in schema.fields().iter().zip(batch.columns()).enumerate() {
    let xlsx_col = col_idx as u16;

    worksheet.write_string(0, xlsx_col, field.name())?;

    let start_row = 1;

    match column_array.data_type() {
      DataType::Boolean => {
        let array = column_array
          .as_any()
          .downcast_ref::<BooleanArray>()
          .ok_or_else(|| anyhow!("expected BooleanArray"))?;

        worksheet.write_column(start_row, xlsx_col, array.iter())?;
      }
      _ => {
        let options = FormatOptions::default();
        let formatter =
          arrow::util::display::ArrayFormatter::try_new(column_array.as_ref(), &options)?;
        let data: Vec<String> = (0..column_array.len())
          .map(|i| formatter.value(i).to_string())
          .collect();
        worksheet.write_column(start_row, xlsx_col, &data)?;
      }
    }
  }

  workbook
    .save(file)
    .map_err(|e| anyhow!("{e}"))?;

  Ok(())
}

pub fn batch_write(
  file: &str,
  batch: &RecordBatch,
  format: &str,
  separator: Option<&str>,
) -> Result<()> {
  if format == "csv" {
    write_csv(file, batch, separator)?;
  } else if format == "parquet" {
    write_parquet(file, batch)?;
  } else if format == "xlsx" {
    write_xlsx(file, batch)?
  }
  Ok(())
}
