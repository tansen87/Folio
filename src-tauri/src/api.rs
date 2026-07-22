use anyhow::Result;
use serde::{Deserialize, Serialize};

use connector::types::{RawArrowData, Title};
use connector::utils;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ArrowResponse {
  /// The total number of rows that were selected.
  pub total: usize,
  /// A preview of the first N records, serialized as an Apache Arrow array
  /// using their IPC format.
  pub data: Vec<u8>,
  pub titles: Option<Vec<Title>>,
  pub sql: Option<String>,

  pub code: i32,
  pub message: String,
  pub elapsed: Option<u128>,
}

impl ArrowResponse {
  pub fn from_raw_data(res: Result<RawArrowData>, elapsed: Option<u128>) -> ArrowResponse {
    let raw = match res {
      Ok(raw) => raw,
      Err(err) => {
        log::error!("Error processing RawArrowData: {}", err);
        return ArrowResponse {
          code: 401,
          elapsed,
          message: err.to_string(),
          ..Self::default()
        };
      }
    };

    match utils::serialize_preview(&raw.batch) {
      Ok(data) => ArrowResponse {
        total: raw.total,
        sql: raw.sql,
        data,
        elapsed,
        titles: raw.titles,
        ..Self::default()
      },
      Err(err) => ArrowResponse {
        code: 401,
        elapsed,
        message: err.to_string(),
        ..Self::default()
      },
    }
  }
}
