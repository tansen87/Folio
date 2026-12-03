//! P0-2: scrolling performance of `DataTable` with 100k rows.
//!
//! The data is generated instead of queried on purpose: it isolates the render layer. If this
//! layer cannot hit 60 FPS, adding DuckDB will only make it worse.

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::base::v_flex;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// 12 columns per row, to stress horizontal scrolling like a real wide table.
const COLUMNS: usize = 12;

pub struct BigTable {
  rows: usize,
  state: Entity<TableState<BigTableDelegate>>,
  /// Benchmark state: current row, collected frame intervals, whether it started.
  bench: Option<Bench>,
}

/// Reproducible scrolling benchmark: a timer drives fixed row jumps and records the real cost
/// of each tick.
///
/// Not "advance per frame", because the platform stops requesting frames when the window is
/// occluded - such samples would measure window visibility, not rendering.
struct Bench {
  row: usize,
  /// Number of timer-driven scrolls (independent of window visibility).
  ticks: usize,
  /// Real intervals between adjacent rendered frames.
  frame_dt: Vec<f32>,
  /// Pure CPU time spent building the view tree per frame.
  cpu: Vec<f32>,
  last_frame: Option<Instant>,
  target_ticks: usize,
  done: bool,
}

pub struct BigTableDelegate {
  rows: usize,
  cells: Arc<Vec<Vec<String>>>,
}

impl TableDelegate for BigTableDelegate {
  fn columns_count(&self, _: &App) -> usize {
    COLUMNS
  }

  fn rows_count(&self, _: &App) -> usize {
    self.rows
  }

  fn column(&self, col_ix: usize, _: &App) -> Column {
    let col = Column::new(format!("c{col_ix}"), format!("column_{col_ix}"))
      .width(px(140.))
      .resizable(true);

    // Numeric columns are right-aligned, as DuckDB shows numbers.
    if col_ix % 3 == 1 {
      col.text_right()
    } else {
      col
    }
  }

  fn render_td(
    &mut self,
    row_ix: usize,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    let text = self.cell_text(row_ix, col_ix, cx);

    // Alternating rows make it obvious when virtual scrolling misaligns row indices.
    let muted = cx.theme().muted_foreground;
    div()
      .when(row_ix % 2 == 1, |d| d.text_color(muted))
      .child(text)
  }

  fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
    self
      .cells
      .get(row_ix)
      .and_then(|r| r.get(col_ix))
      .cloned()
      .unwrap_or_default()
  }
}

impl BigTable {
  pub fn new(rows: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let started = Instant::now();

    let mut cells = Vec::with_capacity(rows);
    for r in 0..rows {
      let mut row = Vec::with_capacity(COLUMNS);
      for c in 0..COLUMNS {
        row.push(match c % 4 {
          0 => format!("row-{r}"),
          1 => format!("{}", r * 7 + c),
          2 => format!("2026-{:02}-{:02}", (r % 12) + 1, (c % 28) + 1),
          _ => format!("value_{}_{}", r % 97, c),
        });
      }
      cells.push(row);
    }
    log::info!(
      "P0-2 generated {rows} rows x {COLUMNS} cols in {:?}",
      started.elapsed()
    );

    let delegate = BigTableDelegate {
      rows,
      cells: Arc::new(cells),
    };

    let state = cx.new(|cx| {
      TableState::new(delegate, window, cx)
        .cell_selectable(true)
        .col_resizable(true)
        .col_movable(true)
    });

    let bench = std::env::var("DUCKLING_P0_BENCH").ok().map(|v| Bench {
      row: 0,
      ticks: 0,
      frame_dt: Vec::with_capacity(1024),
      cpu: Vec::with_capacity(1024),
      last_frame: None,
      target_ticks: v.parse().unwrap_or(300),
      done: false,
    });

    let this = Self { rows, state, bench };

    if this.bench.is_some() {
      // A 16ms timer is independent of window visibility, so scrolling advances at a fixed pace.
      cx.spawn(async move |this, cx| {
        loop {
          cx.background_executor()
            .timer(std::time::Duration::from_millis(16))
            .await;

          let finished = this.update(cx, |this, cx| {
            if this.bench.is_none() {
              return true;
            }
            let rows = this.rows;
            let mut should_report = false;
            {
              let bench = this.bench.as_mut().unwrap();
              if bench.done {
                return true;
              }
              bench.ticks += 1;
              let idle = std::env::var("DUCKLING_P0_IDLE").is_ok();
              if !idle {
                let jump: usize = std::env::var("DUCKLING_P0_JUMP")
                  .ok()
                  .and_then(|v| v.parse().ok())
                  .unwrap_or(200);
                bench.row = (bench.row + jump) % rows.saturating_sub(50);
                let row = bench.row;
                this
                  .state
                  .update(cx, |state, cx| state.scroll_to_row(row, cx));
              } else {
                cx.notify();
              }
              if bench.ticks >= bench.target_ticks {
                bench.done = true;
                should_report = true;
              }
            }
            if should_report {
              if let Some(bench) = this.bench.as_ref() {
                report(bench);
              }
              true
            } else {
              false
            }
          });

          match finished {
            Ok(true) => break,
            Ok(false) => continue,
            Err(_) => break,
          }
        }
      })
      .detach();
    }

    this
  }
}

fn report(bench: &Bench) {
  let warm: usize = std::env::var("DUCKLING_P0_WARM")
    .ok()
    .and_then(|v| v.parse().ok())
    .unwrap_or(20);

  let mut v: Vec<f32> = bench.frame_dt[warm.min(bench.frame_dt.len())..].to_vec();
  let coverage = bench.frame_dt.len() as f32 / bench.ticks.max(1) as f32;

  if v.is_empty() {
    log::warn!(
      "P0-2 BENCH ticks={} frames=0 coverage={:.0}% -- 窗口未被呈现, 无法测量渲染性能",
      bench.ticks,
      coverage * 100.
    );
    std::process::exit(2);
  }

  v.sort_by(|a, b| a.partial_cmp(b).unwrap());
  let n = v.len();
  let mean = v.iter().sum::<f32>() / n as f32;
  let p50 = v[n / 2];
  let p95 = v[((n as f32 * 0.95) as usize).min(n - 1)];
  let worst = v[n - 1];

  let mut c: Vec<f32> = bench.cpu[warm.min(bench.cpu.len())..].to_vec();
  c.sort_by(|a, b| a.partial_cmp(b).unwrap());
  let cpu_p50 = if c.is_empty() {
    0.0
  } else {
    c[c.len() / 2] * 1000.
  };

  log::info!(
    "P0-2 BENCH ticks={} frames={} coverage={:.0}% | cpu_build p50={:.3}ms | frame_dt mean={:.2}ms p50={:.2}ms ({:.0}fps) p95={:.2}ms worst={:.2}ms",
    bench.ticks,
    n,
    coverage * 100.,
    cpu_p50,
    mean * 1000.,
    p50 * 1000.,
    1.0 / p50,
    p95 * 1000.,
    worst * 1000.
  );
  std::process::exit(0);
}

impl Render for BigTable {
  fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
    let render_started = Instant::now();

    if let Some(bench) = self.bench.as_mut() {
      let now = Instant::now();
      if let Some(last) = bench.last_frame {
        bench.frame_dt.push(now.duration_since(last).as_secs_f32());
      }
      bench.last_frame = Some(now);
    }

    let mode = if self.bench.is_some() {
      "BENCH"
    } else {
      "IDLE"
    };
    v_flex()
      .size_full()
      .child(
        div()
          .px_3()
          .py_2()
          .border_b_1()
          .text_sm()
          .child(format!("P0-2 DataTable · rows={} · {}", self.rows, mode)),
      )
      .child(div().flex_1().min_h_0().child(DataTable::new(&self.state)))
      // CPU time for building the view tree only (no GPUI layout / paint / presentation).
      .child({
        if let Some(bench) = self.bench.as_mut() {
          bench.cpu.push(render_started.elapsed().as_secs_f32());
        }
        div().w_0().h_0()
      })
  }
}
