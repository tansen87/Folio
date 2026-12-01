//! P0-4 验证：DuckDB 在 GPUI 事件循环下的异步查询。
//!
//! 核心问题不是「能不能查出结果」，而是**查询期间 UI 是否仍然响应**。
//!
//! 背景：`connector` 的 `DuckDbConnection::query` 声明为 `async fn`，但内部
//! 直接调用同步的 `self.connect()?.query(sql)?`。若在 GPUI 的前台执行器上
//! `.await` 它，整个 UI 会冻结。本验证用两种方式对比：
//!
//! - `inline`  ：直接在监听器里 `block_on`，预期 UI 冻结（反例）
//! - `background`：丢到后台执行器，预期 UI 保持响应（应采用的方案）
//!
//! 判定方式：左侧有一个持续自增的计数器，卡住时它会停止跳动。

use std::time::Instant;

use duckdb::Connection as DuckConn;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// 一个能在内存里造出 200 万行数据的查询，用来放大阻塞效应。
const HEAVY_SQL: &str = "select i as id, i * 2 as doubled, \
  'row-' || i::varchar as label, \
  (i % 97) as bucket \
  from range(2000000) t(i)";

pub struct DuckProbe {
  heartbeat: u64,
  /// 上一次查询耗时（毫秒）。
  last_ms: Option<u128>,
  last_rows: usize,
  running: bool,
  last_error: Option<String>,
  /// 心跳是否在查询期间持续跳动——这是真正的验收指标。
  heartbeat_during_query: Option<u64>,
}

impl DuckProbe {
  pub fn new(cx: &mut Context<Self>) -> Self {
    // 心跳：每 16ms 自增一次。若 UI 线程被阻塞，这个数会停。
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

    // 无人值守模式：按 DUCKLING_P0_AUTO=offload|inline 自动执行一次并退出。
    if let Ok(mode) = std::env::var("DUCKLING_P0_AUTO") {
      let delay = std::time::Duration::from_millis(1200);
      cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let _ = this.update(cx, |this, cx| {
          log::info!("P0-4 AUTO start mode={mode}");
          match mode.as_str() {
            "inline" => this.run_inline(cx),
            _ => this.run_offload(cx),
          }
        });
        // 继续观察 3 秒，让心跳数据有机会积累。
        cx.background_executor()
          .timer(std::time::Duration::from_millis(3000))
          .await;
        std::process::exit(0);
      })
      .detach();
    }

    this
  }

  /// 在后台线程执行查询，主线程只等待结果。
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
      // GPUI 的后台执行器是线程池；同步的 DuckDB 调用放进去不会卡 UI。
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
              log::info!("P0-4 OFFLOAD ok rows={n} elapsed={elapsed}ms heartbeat_delta={}", this.heartbeat_during_query.unwrap_or(0));
            }
            Err(e) => {
              this.last_error = Some(e.clone());
              log::error!("P0-4 OFFLOAD err {e}");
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

  /// 反例：在主线程同步执行，预期心跳停止。
  fn run_inline(&mut self, cx: &mut Context<Self>) {
    if self.running {
      return;
    }
    self.running = true;
    self.last_error = None;
    let start_hb = self.heartbeat;
    let started = Instant::now();

    // 故意阻塞前台：这一步本身就是被验证的问题。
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
          "P0-4 INLINE ok rows={n} elapsed={elapsed}ms heartbeat_delta={}",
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
      .child(div().text_lg().child("P0-4 · DuckDB 异步查询"))
      .child(
        div()
          .text_sm()
          .text_color(muted)
          .child("判定标准：查询期间心跳是否持续增长。心跳停了 = UI 被阻塞。"),
      )
      .child(
        h_flex()
          .gap_4()
          .items_center()
          .child(div().text_2xl().child(format!("♥ {}", self.heartbeat)))
          .child(
            div()
              .text_sm()
              .text_color(muted)
              .child("心跳（16ms 自增）"),
          ),
      )
      .child(
        h_flex()
          .gap_2()
          .child(
            Button::new("offload")
              .primary()
              .label("后台执行（推荐）")
              .on_click(cx.listener(|this, _, _, cx| this.run_offload(cx))),
          )
          .child(
            Button::new("inline")
              .label("主线程直接执行（反例）")
              .on_click(cx.listener(|this, _, _, cx| this.run_inline(cx))),
          ),
      )
      .child(
        div().text_sm().child(format!(
          "状态：{}  耗时：{}  行数：{}",
          if self.running { "查询中…" } else { "空闲" },
          self
            .last_ms
            .map(|m| format!("{m} ms"))
            .unwrap_or_else(|| "—".into()),
          self.last_rows
        )),
      )
      .child(
        div().text_sm().child(format!(
          "查询期间心跳增量：{}",
          self
            .heartbeat_during_query
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".into())
        )),
      )
      .when_some(self.last_error.clone(), |_d, e| {
        div().text_sm().text_color(cx.theme().danger).child(format!("错误：{e}"))
      })
  }
}
