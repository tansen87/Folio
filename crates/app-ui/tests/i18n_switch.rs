//! The language switch actually repaints the window (design 0006 §10).
//!
//! Every acceptance check above this one is a pure-function test of the catalogue; the one
//! thing they cannot prove is that a switch **reaches the window**. GPUI only repaints a view
//! when the view itself is notified, so a missed `cx.observe` would leave most of the
//! interface in the old language while the status bar happily switches.
//!
//! These tests paint real frames and read element bounds from
//! `gpui_kit::base::test_support::snapshots`. Snapshots carry **geometry, not text**, so the
//! assertion is about width: the three title-bar actions are 6 CJK characters wide in Chinese
//! and 22 latin characters wide in English, so a real language switch makes the row
//! measurably wider. (Whether the words themselves are right is pinned by the catalogue
//! tests in `app-service/src/i18n/text.rs`.)
//!
//! The window is built from a temp settings file, never the developer's own configuration.

use app_service::i18n::{LanguagePreference, Locale};
use app_service::settings::{AppSettings, SettingsService};
use app_ui::AppRoot;
use gpui_kit::base::test_support;
use gpui_kit::px;

const ACTIONS: [&str; 3] = ["title-open", "title-new", "title-import"];

fn action_row_width(cx: &mut gpui_kit::VisualTestContext) -> gpui_kit::Pixels {
  cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .filter(|snapshot| {
        let name = format!("{:?}", snapshot.path().last());
        ACTIONS.iter().any(|id| name.contains(id))
      })
      .map(|snapshot| snapshot.bounds().size.width)
      .fold(px(0.), |sum, width| sum + width)
  })
}

fn settings_with(language: LanguagePreference) -> SettingsService {
  let dir = tempfile::tempdir().expect("临时目录");
  // Leak the temp dir: `SettingsService` keeps only the path, and the file must outlive the
  // window that reads it. A few KB per test run is not worth the plumbing.
  let dir = Box::leak(Box::new(dir));
  let service = SettingsService::at(dir.path().join("settings.json"));
  service
    .save(&AppSettings {
      language,
      ..AppSettings::default()
    })
    .expect("写入设置");
  service
}

#[gpui_kit::test]
fn switching_to_english_widens_the_title_bar_actions(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let service = settings_with(LanguagePreference::ZhHans);
  let (view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(service, window, cx));
  cx.run_until_parked();

  let zh_width = action_row_width(cx);
  assert!(zh_width > px(0.), "标题栏动作按钮必须出现在快照里");

  cx.update(|_, cx| {
    view.update(cx, |root, cx| root.set_language(LanguagePreference::En, cx));
  });
  cx.run_until_parked();

  let en_width = action_row_width(cx);
  assert!(
    en_width > zh_width,
    "切换到英文后标题栏动作应变宽(中文 6 个字宽, 英文 22 个字符宽): {zh_width:?} -> {en_width:?}"
  );
}

/// The other direction, straight from the settings file: no switch at all, the window simply
/// starts in English when the file says so.
#[gpui_kit::test]
fn a_settings_file_saying_english_starts_english(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);

  let service = settings_with(LanguagePreference::En);
  let (view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(service, window, cx));
  cx.run_until_parked();

  let locale = cx.update(|_, cx| view.read(cx).locale(cx));
  assert_eq!(locale, Locale::En);

  // And the render reflects it: the English row is wider than the Chinese one would be.
  let en_width = action_row_width(cx);
  assert!(en_width > px(0.), "标题栏动作按钮必须出现在快照里");

  cx.update(|_, cx| {
    view.update(cx, |root, cx| {
      root.set_language(LanguagePreference::ZhHans, cx)
    });
  });
  cx.run_until_parked();

  let zh_width = action_row_width(cx);
  assert!(
    zh_width < en_width,
    "切回中文后标题栏动作应变窄: {en_width:?} -> {zh_width:?}"
  );
}
