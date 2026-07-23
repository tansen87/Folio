use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::utils::detect_separator;

const DEFAULT_CHUNK_SIZE: usize = 2_000_000;

pub async fn csv2duckdb(
  path: String,
  quote: String,
  table_name: String,
  all_varchar: String,
) -> Result<String, String> {
  csv2duckdb_with_options(path, quote, table_name, all_varchar, None).await
}

pub async fn csv2duckdb_with_options(
  path: String,
  quote: String,
  table_name: String,
  all_varchar: String,
  chunk_size: Option<usize>,
) -> Result<String, String> {
  let parent_path = Path::new(&path).parent().unwrap().to_str().unwrap();
  let file_stem = Path::new(&path).file_stem().unwrap().to_str().unwrap();
  let mut db_path = PathBuf::from(parent_path);
  db_path.push(format!("{file_stem}.duckdb"));

  let sep = detect_separator(&path).map_err(|e| e.to_string())?;
  let sep_str = String::from(sep as char);

  let conn = duckdb::Connection::open(&db_path)
    .map_err(|e| format!("Failed to open duckdb connection: {e}"))?;

  // For large files, always use direct import — DuckDB's parallel reader
  // handles multi-GB files better than Rust-side splitting ever could.
  // Only split when the caller explicitly requests a small chunk_size.
  let file_size = std::fs::metadata(&path)
    .map(|m| m.len())
    .unwrap_or(0);

  let should_split = match chunk_size {
    Some(cs) if cs > 0 && file_size > 0 => {
      // Skip splitting for files > 4GB — DuckDB's native parallel reader
      // is faster than reading the file 3x in Rust.
      if file_size > 8 * 1024 * 1024 * 1024 {
        false
      } else {
        should_split_file(&path, cs)?
      }
    }
    _ => false,
  };

  if !should_split {
    return import_direct(&conn, &path, &table_name, &sep_str, &quote, &all_varchar);
  }

  let cs = chunk_size.unwrap_or(DEFAULT_CHUNK_SIZE);
  import_with_split(&conn, &path, &table_name, &sep_str, &quote, &all_varchar, cs)
}

fn should_split_file(path: &str, chunk_size: usize) -> Result<bool, String> {
  let file = File::open(path).map_err(|e| format!("Failed to open CSV: {e}"))?;
  let reader = BufReader::new(file);
  let mut line_count = 0usize;
  for _line in reader.lines() {
    line_count += 1;
    if line_count > chunk_size {
      return Ok(true);
    }
  }
  Ok(false)
}

fn import_direct(
  conn: &duckdb::Connection,
  path: &str,
  table_name: &str,
  sep_str: &str,
  quote: &str,
  all_varchar: &str,
) -> Result<String, String> {
  let sql = format!(
    "CREATE TABLE {table_name} AS 
    SELECT * FROM read_csv(
      '{path}',
      delim='{sep_str}',
      quote='{quote}',
      all_varchar={all_varchar},
      parallel=true,
      sample_size=1000,
      buffer_size=33554432
    );"
  );
  conn
    .execute_batch(&sql)
    .map_err(|e| format!("{e}"))?;
  Ok("CSV imported successfully into DuckDB".to_string())
}

fn import_with_split(
  conn: &duckdb::Connection,
  path: &str,
  table_name: &str,
  sep_str: &str,
  quote: &str,
  all_varchar: &str,
  chunk_size: usize,
) -> Result<String, String> {
  let parent = Path::new(path).parent().unwrap();
  let file_stem = Path::new(path).file_stem().unwrap().to_str().unwrap();

  let file = File::open(path).map_err(|e| format!("Failed to open CSV: {e}"))?;
  let mut reader = BufReader::new(file);

  let mut header = String::new();
  reader
    .read_line(&mut header)
    .map_err(|e| format!("Failed to read header: {e}"))?;
  let header = header.trim_end_matches(|c| c == '\n' || c == '\r');
  if header.is_empty() {
    return Err("CSV file has no header".to_string());
  }

  let mut chunk_files: Vec<PathBuf> = Vec::new();
  let mut line_buf = String::new();
  let mut in_quoted_field = false;
  let mut line_count = 0usize;
  let mut chunk_lines: Vec<String> = Vec::new();

  loop {
    line_buf.clear();
    let bytes_read = reader
      .read_line(&mut line_buf)
      .map_err(|e| format!("Failed to read CSV: {e}"))?;
    if bytes_read == 0 {
      if !chunk_lines.is_empty() {
        let chunk_path = flush_chunk(parent, file_stem, chunk_files.len(), &header, &chunk_lines)?;
        chunk_files.push(chunk_path);
      }
      break;
    }

    let trimmed = line_buf.trim_end_matches(|c| c == '\n' || c == '\r');

    if in_quoted_field {
      chunk_lines.push(trimmed.to_string());
      if count_unescaped_quotes(trimmed, quote) % 2 == 1 {
        in_quoted_field = false;
      }
      line_count += 1;
      if line_count >= chunk_size {
        let chunk_path = flush_chunk(parent, file_stem, chunk_files.len(), &header, &chunk_lines)?;
        chunk_files.push(chunk_path);
        chunk_lines.clear();
        line_count = 0;
      }
      continue;
    }

    chunk_lines.push(trimmed.to_string());
    if count_unescaped_quotes(trimmed, quote) % 2 == 1 {
      in_quoted_field = true;
    }
    line_count += 1;

    if line_count >= chunk_size && !in_quoted_field {
      let chunk_path = flush_chunk(parent, file_stem, chunk_files.len(), &header, &chunk_lines)?;
      chunk_files.push(chunk_path);
      chunk_lines.clear();
      line_count = 0;
    }
  }

  if chunk_files.is_empty() {
    return Err("CSV file has no data rows".to_string());
  }

  let temp_tables: Vec<String> = chunk_files
    .iter()
    .enumerate()
    .map(|(i, _)| format!("_chunk_{table_name}_{i}"))
    .collect();

  for (i, chunk_path) in chunk_files.iter().enumerate() {
    let chunk_path_str = chunk_path.to_str().unwrap();
    let temp = &temp_tables[i];
    let sql = format!(
      "CREATE TEMPORARY TABLE {temp} AS SELECT * FROM read_csv('{chunk_path_str}', delim='{sep_str}', quote='{quote}', all_varchar={all_varchar}, parallel=true, sample_size=1000, buffer_size=2097152);"
    );
    conn
      .execute_batch(&sql)
      .map_err(|e| {
        cleanup_files(&chunk_files);
        format!("Failed to import chunk {i}: {e}")
      })?;
  }

  if temp_tables.len() == 1 {
    let sql = format!(
      "CREATE TABLE {table_name} AS SELECT * FROM {};",
      temp_tables[0]
    );
    conn.execute_batch(&sql).map_err(|e| {
      cleanup_files(&chunk_files);
      format!("Failed to create table from chunk: {e}")
    })?;
  } else {
    // Create table from first chunk, then INSERT INTO for the rest.
    // This avoids the overhead of building a giant UNION ALL statement.
    let sql = format!(
      "CREATE TABLE {table_name} AS SELECT * FROM {};",
      temp_tables[0]
    );
    conn.execute_batch(&sql).map_err(|e| {
      cleanup_files(&chunk_files);
      format!("Failed to create table from first chunk: {e}")
    })?;

    for t in &temp_tables[1..] {
      let sql = format!("INSERT INTO {table_name} SELECT * FROM {t};");
      conn.execute_batch(&sql).map_err(|e| {
        cleanup_files(&chunk_files);
        format!("Failed to merge chunk: {e}")
      })?;
    }
  }

  cleanup_files(&chunk_files);
  Ok(format!(
    "CSV imported successfully into DuckDB (split into {} chunks)",
    chunk_files.len()
  ))
}

fn flush_chunk(
  parent: &Path,
  file_stem: &str,
  index: usize,
  header: &str,
  lines: &[String],
) -> Result<PathBuf, String> {
  let chunk_path = parent.join(format!("{file_stem}_chunk_{index}.csv"));
  let file = File::create(&chunk_path)
    .map_err(|e| format!("Failed to create chunk file: {e}"))?;
  let mut writer = BufWriter::new(file);
  writeln!(writer, "{header}")
    .map_err(|e| format!("Failed to write chunk header: {e}"))?;
  for line in lines {
    writeln!(writer, "{line}").map_err(|e| format!("Failed to write chunk line: {e}"))?;
  }
  writer
    .flush()
    .map_err(|e| format!("Failed to flush chunk file: {e}"))?;
  Ok(chunk_path)
}

fn count_unescaped_quotes(s: &str, quote: &str) -> usize {
  let q = quote.as_bytes()[0];
  let mut count = 0usize;
  let bytes = s.as_bytes();
  let mut i = 0;
  while i < bytes.len() {
    if bytes[i] == q {
      count += 1;
      if i + 1 < bytes.len() && bytes[i + 1] == q {
        i += 2;
        continue;
      }
    }
    i += 1;
  }
  count
}

fn cleanup_files(files: &[PathBuf]) {
  for f in files {
    let _ = std::fs::remove_file(f);
  }
}
