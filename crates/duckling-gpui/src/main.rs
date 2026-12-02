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
          .child("gpui-kit 0.11.0 基线可用, 窗口创建成功"),
      )
  }
}

/// Application entry point.
///
/// Three run modes (`DUCKLING_P0` environment variable):
///
/// - unset -> normal P1 main window (default);
/// - `hello` / `table` / `ime` / `duckdb` -> one of the P0 verification views.
///
/// The P0 entries stay so a baseline check can be re-run at every later stage (e.g. after a
/// `gpui-kit` upgrade, against the §11.2 performance and IME conclusions).
fn main() {
  env_logger::init();

  let mode: Option<Arc<str>> = std::env::var("DUCKLING_P0").ok().map(|v| v.into());
  log::info!("mode = {:?}", mode.as_deref().unwrap_or("app"));

  gpui_kit::application()
    // Use `AllAssets` rather than the default `Assets`: the latter embeds only the 106 default
    // component icons, while `database` / `table` / `sun-moon` live in the full Lucide set.
    .with_assets(gpui_kit::assets::AllAssets)
    .run(move |cx| {
      // Must run before any window opens: `init` registers the Root and global state.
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
          // Unset -> the P1 main window.
          None => {
            let root = cx.new(|cx| AppRoot::new(window, cx));
            // Accept a path at startup (P4 file associations use the same route).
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

/// Unify the main views of every version into one type, working around `open_window` requiring a single `Entity<V>` type.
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
