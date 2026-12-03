//! Probe `duckdb`: async queries inside GPUI's event loop.
//!
//! The question is not "can it return rows" but **whether the UI stays responsive during the
//! query**.
//!
//! `datasource`'s `DuckDbConnection::query` is declared `async fn` but calls the synchronous
//! `self.connect()?.query(sql)?` inside. Awaiting it on GPUI's foreground executor freezes the
//! whole UI. This probe contrasts two paths:
//!
//! - `inline`: `block_on` directly in the listener; the UI is expected to freeze (bad example);
//! - `background`: offload to the background executor; the UI should stay responsive (the
//!   approach to use).
//!
//! How to judge: a counter on the left keeps incrementing; it stops ticking when the UI stalls.

use std::time::Instant;

use duckdb::Connection as DuckConn;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A query that builds 2M rows in memory, to magnify the blocking effect.
const HEAVY_SQL: &str = "select i as id, i * 2 as doubled, \
  'row-' || i::varchar as label, \
  (i % 97) as bucket \
  from range(2000000) t(i)";

pub struct DuckProbe {
  heartbeat: u64,
  /// Duration of the last query (ms).
  last_ms: Option<u128>,
  last_rows: usize,
  running: bool,
  last_error: Option<String>,
  /// Whether the heartbeat kept ticking during the query - the real acceptance metric.
  heartbeat_during_query: Option<u64>,
}

impl DuckProbe {
  pub fn new(cx: &mut Context<Self>) -> Self {
    // Heartbeat: +1 every 16ms. If the UI thread blocks, this number stops.
    cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor()
          .timer(std::time::Duration::from_millis(16))
          .await;
        if this
          .update(cx, |this, cx| {
            this.heartbeat += 1;
            cx.notify();
          })
          .is_err()
        {
          break;
        }
      }
    })
    .detach();

    let this = Self {
      heartbeat: 0,
      last_ms: None,
      last_rows: 0,
      running: false,
      last_error: None,
      heartbeat_during_query: None,
    };

    // Unattended mode: run once according to FOLIO_PROBE_AUTO=offload|inline, then exit.
    if let Ok(mode) = std::env::var("FOLIO_PROBE_AUTO") {
      let delay = std::time::Duration::from_millis(1200);
      cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let _ = this.update(cx, |this, cx| {
          log::info!("probe:duckdb AUTO start mode={mode}");
          match mode.as_str() {
            "inline" => this.run_inline(cx),
            _ => this.run_offload(cx),
          }
        });
        // Keep watching for 3 more seconds so heartbeat samples can accumulate.
        cx.background_executor()
          .timer(std::time::Duration::from_millis(3000))
          .await;
        std::process::exit(0);
      })
      .detach();
    }

    this
  }

  /// Run the query on a background thread; the main thread only waits for the result.
  fn run_offload(&mut self, cx: &mut Context<Self>) {
    if self.running {
      return;
    }
    self.running = true;
    self.last_error = None;
    let start_hb = self.heartbeat;
    let started = Instant::now();
    cx.notify();

    cx.spawn(async move |this, cx| {
      // GPUI's background executor is a thread pool; synchronous DuckDB calls there do not block the UI.
      let result = cx
        .background_executor()
        .spawn(async move {
          let conn = DuckConn::open_in_memory().map_err(|e| e.to_string())?;
          let mut stmt = conn.prepare(HEAVY_SQL).map_err(|e| e.to_string())?;
          let rows = stmt
            .query_map([], |row| {
              let id: i64 = row.get(0)?;
              let doubled: i64 = row.get(1)?;
              let label: String = row.get(2)?;
              let bucket: i64 = row.get(3)?;
              Ok((id, doubled, label, bucket))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
          Ok::<usize, String>(rows.len())
        })
        .await;

      let elapsed = started.elapsed().as_millis();
      let end_hb = this
        .update(cx, |this, cx| {
          this.running = false;
          this.last_ms = Some(elapsed);
          this.heartbeat_during_query = Some(this.heartbeat.saturating_sub(start_hb));
          match result {
            Ok(n) => {
              this.last_rows = n;
              log::info!(
                "probe:duckdb OFFLOAD ok rows={n} elapsed={elapsed}ms heartbeat_delta={}",
                this.heartbeat_during_query.unwrap_or(0)
              );
            }
            Err(e) => {
              this.last_error = Some(e.clone());
              log::error!("probe:duckdb OFFLOAD err {e}");
            }
          }
          cx.notify();
          this.heartbeat
        })
        .unwrap_or(0);
      let _ = end_hb;
    })
    .detach();
  }

  /// Bad example: run synchronously on the main thread; the heartbeat is expected to stall.
  fn run_inline(&mut self, cx: &mut Context<Self>) {
    if self.running {
      return;
    }
    self.running = true;
    self.last_error = None;
    let start_hb = self.heartbeat;
    let started = Instant::now();

    // Deliberately block the foreground: that is the very problem under test.
    let result = (|| -> Result<usize, String> {
      let conn = DuckConn::open_in_memory().map_err(|e| e.to_string())?;
      let mut stmt = conn.prepare(HEAVY_SQL).map_err(|e| e.to_string())?;
      let rows = stmt
        .query_map([], |row| {
          let id: i64 = row.get(0)?;
          let doubled: i64 = row.get(1)?;
          let label: String = row.get(2)?;
          let bucket: i64 = row.get(3)?;
          Ok((id, doubled, label, bucket))
        })
        .map_err(|e| e.to_string())?
        .count();
      Ok(rows)
    })();

    let elapsed = started.elapsed().as_millis();
    self.running = false;
    self.last_ms = Some(elapsed);
    self.heartbeat_during_query = Some(self.heartbeat.saturating_sub(start_hb));
    match result {
      Ok(n) => {
        self.last_rows = n;
        log::info!(
          "probe:duckdb INLINE ok rows={n} elapsed={elapsed}ms heartbeat_delta={}",
          self.heartbeat_during_query.unwrap_or(0)
        );
      }
      Err(e) => {
        self.last_error = Some(e);
      }
    }
    cx.notify();
  }
}

impl Render for DuckProbe {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;

    v_flex()
      .size_full()
      .gap_3()
      .p_6()
      .child(div().text_lg().child("probe:duckdb · 后台线程 vs 主线程"))
      .child(
        div()
          .text_sm()
          .text_color(muted)
          .child("判定标准: 查询期间心跳是否持续增长.心跳停了 = UI 被阻塞."),
      )
      .child(
        h_flex()
          .gap_4()
          .items_center()
          .child(div().text_2xl().child(format!("♥ {}", self.heartbeat)))
          .child(div().text_sm().text_color(muted).child("心跳(16ms 自增)")),
      )
      .child(
        h_flex()
          .gap_2()
          .child(
            Button::new("offload")
              .primary()
              .label("后台执行(推荐)")
              .on_click(cx.listener(|this, _, _, cx| this.run_offload(cx))),
          )
          .child(
            Button::new("inline")
              .label("主线程直接执行(反例)")
              .on_click(cx.listener(|this, _, _, cx| this.run_inline(cx))),
          ),
      )
      .child(div().text_sm().child(format!(
          "状态: {}  耗时: {}  行数: {}",
          if self.running { "查询中…" } else { "空闲" },
          self
            .last_ms
            .map(|m| format!("{m} ms"))
            .unwrap_or_else(|| "-".into()),
          self.last_rows
        )))
      .child(div().text_sm().child(format!(
          "查询期间心跳增量: {}",
          self
            .heartbeat_during_query
            .map(|n| n.to_string())
            .unwrap_or_else(|| "-".into())
        )))
      .when_some(self.last_error.clone(), |_d, e| {
        div()
          .text_sm()
          .text_color(cx.theme().danger)
          .child(format!("错误: {e}"))
      })
  }
}
