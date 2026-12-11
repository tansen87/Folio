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

/// Same, but in English: the longest translation of the footer label is what has to fit next to
/// two buttons in the `Available` phase.
fn english_settings() -> SettingsService {
  let dir = tempfile::tempdir().expect("临时目录");
  let dir = Box::leak(Box::new(dir));
  let service = SettingsService::at(dir.path().join("settings.json"));
  service
    .save(&AppSettings {
      language: LanguagePreference::En,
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

/// 失败态: 「重新检查」和「启动时自动检查更新」必须落在同一行, 按钮贴面板右缘.
///
/// 之前两者各占一行(按钮行在分隔线之上, 复选框在分隔线之下), 面板高度随状态变化, 开关也跟着上下跳.
/// 快照只给几何, 所以断言用「纵向区间相交」表示同一行, 用按钮右缘到面板右缘的距离表示靠右.
#[gpui_kit::test]
fn the_retry_button_shares_the_footer_row_with_the_auto_check_switch(
  cx: &mut gpui_kit::TestAppContext,
) {
  cx.update(app_ui::init);

  let (view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(settings(), window, cx));
  cx.run_until_parked();

  let panel = cx.update(|_, cx| view.read(cx).update_panel());
  panel.update(cx, |panel, cx| {
    panel.apply(
      Err(app_service::ServiceError::Update(
        "io: invalid peer certificate: UnknownIssuer".to_string(),
      )),
      cx,
    );
    panel.set_open(true, cx);
  });
  cx.run_until_parked();

  let surface = bounds(cx, "update-panel").expect("面板打开时必须绘制");
  let auto = bounds(cx, "update-auto").expect("自动检查开关必须绘制");
  let retry = bounds(cx, "update-retry").expect("检查失败时必须有重新检查按钮");

  assert!(
    auto.origin.y < retry.origin.y + retry.size.height
      && retry.origin.y < auto.origin.y + auto.size.height,
    "重新检查应与自动检查开关同一行: switch y={:?} h={:?}, retry y={:?} h={:?}",
    auto.origin.y,
    auto.size.height,
    retry.origin.y,
    retry.size.height
  );
  assert!(
    retry.origin.x > auto.origin.x,
    "重新检查必须在开关右侧: switch.x={:?} retry.x={:?}",
    auto.origin.x,
    retry.origin.x
  );

  let right_edge = retry.origin.x + retry.size.width;
  let panel_edge = surface.origin.x + surface.size.width - px(12.);
  assert!(
    right_edge >= panel_edge - px(2.) && right_edge <= panel_edge + px(2.),
    "重新检查应贴住面板右缘(内边距 12 px): 按钮右缘 {:?}, 期望 {:?}",
    right_edge,
    panel_edge
  );
}

/// 英文 + 有可用更新: 两个按钮 + 最长的那条开关文案, 一整行也不能溢出.
///
/// 开关文案 `flex_1().truncate()` 先让出宽度, 按钮 `flex_shrink_0`, 所以断言按钮仍在面板内、
/// 开关仍贴在左缘.
#[gpui_kit::test]
fn two_buttons_and_the_long_english_label_still_fit_one_row(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let (view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(english_settings(), window, cx));
  cx.run_until_parked();

  let panel = cx.update(|_, cx| view.read(cx).update_panel());
  panel.update(cx, |panel, cx| {
    panel.apply(Ok(available_status()), cx);
    panel.set_open(true, cx);
  });
  cx.run_until_parked();

  let surface = bounds(cx, "update-panel").expect("面板打开时必须绘制");
  let auto = bounds(cx, "update-auto").expect("自动检查开关必须绘制");
  let download = bounds(cx, "update-download").expect("有可用更新时必须有下载按钮");

  let panel_left = surface.origin.x + px(12.);
  assert!(
    auto.origin.x >= panel_left - px(2.) && auto.origin.x <= panel_left + px(2.),
    "开关必须留在面板左缘: 实际 {:?}, 期望 {:?}",
    auto.origin.x,
    panel_left
  );

  let right_edge = download.origin.x + download.size.width;
  let panel_right = surface.origin.x + surface.size.width - px(12.);
  assert!(
    right_edge >= panel_right - px(2.) && right_edge <= panel_right + px(2.),
    "下载按钮必须贴住面板右缘: 实际 {:?}, 期望 {:?}",
    right_edge,
    panel_right
  );
  assert!(
    download.origin.x > auto.origin.x,
    "按钮必须在开关右侧: switch.x={:?} download.x={:?}",
    auto.origin.x,
    download.origin.x
  );
}
