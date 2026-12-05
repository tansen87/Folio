//! The update entry lives in the title bar (design 0007 §"位置与形态").
//!
//! Three things only a painted frame can prove:
//!
//! 1. `title-update` exists and keeps the 28×28 cell shared with language / theme;
//! 2. the language button stays to its **right** (the order is 更新 · 语言 · 主题);
//! 3. a 5×5 badge appears only when a newer version is available, and does not change the
//!    button's geometry.
//!
//! Snapshots carry geometry, not text (same constraint as `tests/i18n_switch.rs`), so the
//! assertions are about bounds. The panel phases are driven through
//! `AppRoot::update_panel()` so the test never touches the network.

use app_service::i18n::LanguagePreference;
use app_service::settings::{AppSettings, SettingsService};
use app_service::update::{Manifest, UpdateStatus, current_target};
use app_ui::AppRoot;
use gpui_kit::base::test_support;
use gpui_kit::px;

fn settings() -> SettingsService {
  let dir = tempfile::tempdir().expect("临时目录");
  // Leak the temp dir: the service keeps only the path and the window must outlive it.
  let dir = Box::leak(Box::new(dir));
  let service = SettingsService::at(dir.path().join("settings.json"));
  service
    .save(&AppSettings {
      language: LanguagePreference::ZhHans,
      ..AppSettings::default()
    })
    .expect("写入设置");
  service
}

/// A newer release for the platform this test is running on.
fn available_status() -> UpdateStatus {
  let target = current_target();
  let json = format!(
    r#"{{"version":"0.2.0","notes":"notes","platforms":{{"{target}":{{"url":"https://example.com/Folio.exe","signature":"sig"}}}}}}"#
  );
  let manifest = Manifest::parse(json.as_bytes()).expect("fixture parses");
  UpdateStatus::Available(
    manifest
      .for_target(target)
      .expect("the fixture targets the running platform"),
  )
}

/// Paint one frame and read the bounds of the last element whose id contains `id`.
fn bounds(
  cx: &mut gpui_kit::VisualTestContext,
  id: &str,
) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
  cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .find(|snapshot| format!("{:?}", snapshot.path().last()).contains(id))
      .map(|snapshot| snapshot.bounds())
  })
}

#[gpui_kit::test]
fn the_update_button_is_left_of_language_and_badges_only_when_available(
  cx: &mut gpui_kit::TestAppContext,
) {
  cx.update(app_ui::init);

  let (view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(settings(), window, cx));
  cx.run_until_parked();

  let update = bounds(cx, "title-update").expect("title-update must render");
  let language = bounds(cx, "title-language").expect("title-language must render");

  assert!(
    update.size.width >= px(27.) && update.size.width <= px(29.),
    "更新按钮必须保持 28 px 宽, 实际 {:?}",
    update.size.width
  );
  assert!(
    language.origin.x > update.origin.x,
    "语言按钮应在更新按钮右侧: update.x={:?} language.x={:?}",
    update.origin.x,
    language.origin.x
  );

  assert!(
    bounds(cx, "update-dot").is_none(),
    "没有新版本时不应出现铜点"
  );

  let panel = cx.update(|_, cx| view.read(cx).update_panel());
  panel.update(cx, |panel, cx| panel.apply(Ok(available_status()), cx));
  cx.run_until_parked();

  let dot = bounds(cx, "update-dot").expect("发现新版本时必须出现角标");
  assert!(
    dot.size.width >= px(4.) && dot.size.width <= px(6.),
    "角标应为 5 px 圆点, 实际宽 {:?}",
    dot.size.width
  );
  assert!(
    dot.size.height >= px(4.) && dot.size.height <= px(6.),
    "角标应为 5 px 圆点, 实际高 {:?}",
    dot.size.height
  );

  // The badge overlays the button instead of widening it.
  let updated = bounds(cx, "title-update").expect("title-update must still render");
  assert!(
    updated.size.width >= px(27.) && updated.size.width <= px(29.),
    "角标不应改变按钮几何, 实际 {:?}",
    updated.size.width
  );
}

#[gpui_kit::test]
fn opening_the_panel_renders_a_320_px_surface(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let (view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(settings(), window, cx));
  cx.run_until_parked();

  // Land a result first, so opening the panel renders instead of hitting the network.
  let panel = cx.update(|_, cx| view.read(cx).update_panel());
  panel.update(cx, |panel, cx| {
    panel.apply(Ok(UpdateStatus::UpToDate), cx);
    panel.set_open(true, cx);
  });
  cx.run_until_parked();

  let surface = bounds(cx, "update-panel").expect("面板打开时必须绘制");
  assert!(
    surface.size.width >= px(319.) && surface.size.width <= px(321.),
    "面板宽度应为 320 px, 实际 {:?}",
    surface.size.width
  );
}
