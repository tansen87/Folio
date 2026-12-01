// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod p0;

use std::sync::Arc;

use gpui_kit::base::v_flex;
use gpui_kit::component::label::Label;
use gpui_kit::*;

struct Hello;

impl Render for Hello {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    v_flex()
      .size_full()
      .items_center()
      .justify_center()
      .gap_2()
      .child(Label::new("DUCKLING · P0-1"))
      .child(div().text_sm().child("gpui-kit 0.11.0 基线可用，窗口创建成功"))
  }
}

fn main() {
  env_logger::init();

  let which: Arc<str> = std::env::var("DUCKLING_P0")
    .unwrap_or_else(|_| "hello".into())
    .into();
  log::info!("P0 mode = {which}");

  gpui_kit::application()
    .with_assets(gpui_kit::assets::Assets)
    .run(move |cx| {
      gpui_kit::init(cx);

      let mode = which.clone();
      gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
        match mode.as_ref() {
          "table" => {
            let rows: usize = std::env::var("DUCKLING_P0_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
            let view = cx.new(|cx| p0::big_table::BigTable::new(rows, window, cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          "duckdb" => {
            let view = cx.new(|cx| p0::duck_probe::DuckProbe::new(cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          "ime" => {
            let view = cx.new(|cx| p0::ime_probe::ImeProbe::new(window, cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          _ => {
            let view = cx.new(|_| Hello);
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
        }
      })
      .expect("failed to open window");
    });
}

/// 把各验证 view 收成同一个类型，绕开 `open_window` 对返回 `Entity<V>` 的单一类型要求。
struct Shell {
  inner: AnyView,
}

impl Shell {
  fn new(view: AnyView) -> Self {
    Self { inner: view }
  }
}

impl Render for Shell {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child(self.inner.clone())
  }
}
