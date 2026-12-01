// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod p0;

use std::sync::Arc;

use app_ui::AppRoot;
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
      .child(
        div()
          .text_sm()
          .child("gpui-kit 0.11.0 基线可用，窗口创建成功"),
      )
  }
}

/// 应用入口。
///
/// 三种运行模式（`DUCKLING_P0` 环境变量）：
///
/// - 未设置 → 正常启动 P1 主界面（默认）
/// - `hello` / `table` / `ime` / `duckdb` → P0 的单项验证视图
///
/// 保留 P0 入口是为了让基线验证项在后续每个阶段仍可复跑（例如升级
/// `gpui-kit` 之后对照 §11.2 的性能与输入法结论）。
fn main() {
  env_logger::init();

  let mode: Option<Arc<str>> = std::env::var("DUCKLING_P0").ok().map(|v| v.into());
  log::info!("mode = {:?}", mode.as_deref().unwrap_or("app"));

  gpui_kit::application()
    // 用 `AllAssets` 而非默认的 `Assets`：后者只内嵌 106 个组件默认图标，
    // 我们需要的 `database` / `table` / `sun-moon` 都在完整 Lucide 集里。
    .with_assets(gpui_kit::assets::AllAssets)
    .run(move |cx| {
      // 必须在打开任何窗口之前调用：`init` 会注册 Root 与各类全局状态。
      app_ui::init(cx);

      let mode = mode.clone();
      gpui_kit::open_window(
        WindowOptions {
          titlebar: Some(TitlebarOptions {
            title: Some("DUCKLING".into()),
            ..Default::default()
          }),
          window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1200.), px(820.)),
            cx,
          ))),
          ..Default::default()
        },
        cx,
        move |window, cx| match mode.as_deref() {
          // 未指定 → P1 主界面。
          None => {
            let root = cx.new(|cx| AppRoot::new(window, cx));
            // 支持直接传路径启动（P4 的文件关联会用到同一条路径）。
            if let Ok(path) = std::env::var("DUCKLING_OPEN") {
              let is_folder = std::path::Path::new(&path).is_dir();
              let lower = path.to_lowercase();
              root.update(cx, |root, cx| {
                if is_folder {
                  root.open_folder(path, cx);
                } else if lower.ends_with(".duckdb") {
                  root.open_duckdb(path, cx);
                } else {
                  root.open_file(path, cx);
                }
              });
            }
            cx.new(|_| Shell::new(AnyView::from(root)))
          }
          Some("table") => {
            let rows: usize = std::env::var("DUCKLING_P0_ROWS")
              .ok()
              .and_then(|v| v.parse().ok())
              .unwrap_or(100_000);
            let view = cx.new(|cx| p0::big_table::BigTable::new(rows, window, cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          Some("duckdb") => {
            let view = cx.new(p0::duck_probe::DuckProbe::new);
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          Some("ime") => {
            let view = cx.new(|cx| p0::ime_probe::ImeProbe::new(window, cx));
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
          _ => {
            let view = cx.new(|_| Hello);
            cx.new(|_| Shell::new(AnyView::from(view)))
          }
        },
      )
      .expect("failed to open window");
    });
}

/// 把各版本的主视图收成同一个类型，绕开 `open_window` 对返回 `Entity<V>` 的单一类型要求。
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
