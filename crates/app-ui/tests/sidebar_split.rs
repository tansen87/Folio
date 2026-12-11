//! The sidebar split must actually move (design guide: resizable regions).
//!
//! The report that started this was "the line between the source tree and the SQL editor
//! cannot be dragged left or right": the tree was a fixed 272 px column whose right edge was
//! only a `border_r_1`, so the line looked draggable and was not. Geometry maths would not
//! have caught it, so these tests dispatch a **real pointer sequence** on the divider and then
//! read the result back:
//!
//! 1. the split opens at the width `settings.json` remembers;
//! 2. pressing, moving and releasing on the divider moves the split there **and** writes the
//!    new width back, so the next launch does not silently return to 272;
//! 3. the drag stops at the sidebar's own limits instead of squeezing the work area out.
//!
//! The divider is Kit's own `resize_handle`, which registers its band in
//! `gpui_base::test_support`, so its bounds come from a really painted frame rather than from
//! a guess about the layout. The window is built from a temp settings file, never the
//! developer's own configuration.

use app_service::settings::{AppSettings, SettingsService};
use app_ui::AppRoot;
use gpui_kit::base::test_support;
use gpui_kit::{Bounds, Modifiers, MouseButton, Pixels, VisualTestContext, point, px};

/// The `ResizablePanel` group names its handles `("resizable-handle", index)`.
const DIVIDER: &str = "resizable-handle";

fn settings_with_sidebar(width: f32) -> SettingsService {
  let dir = tempfile::tempdir().expect("临时目录");
  // Leak the temp dir: `SettingsService` keeps only the path, and the file has to outlive the
  // window that reads it. A few KB per test run is not worth the plumbing.
  let dir = Box::leak(Box::new(dir));
  let service = SettingsService::at(dir.path().join("settings.json"));
  service
    .save(&AppSettings {
      sidebar_width: width,
      ..AppSettings::default()
    })
    .expect("写入设置");
  service
}

/// The divider's grab band, measured from a painted frame.
fn divider(cx: &mut VisualTestContext) -> Bounds<Pixels> {
  cx.update(|window, cx| {
    window.draw(cx).clear(cx);
    test_support::snapshots(window)
      .into_iter()
      .find(|snapshot| format!("{:?}", snapshot.path().last()).contains(DIVIDER))
      .map(|snapshot| snapshot.bounds())
      .expect("分隔线必须出现在快照里: 侧栏和工作区之间要有一条可拖动的 resize handle")
  })
}

/// The x of the split itself.
///
/// The grab band is 9 px wide and straddles the seam (4 px into the tree, 5 px into the work
/// area), so the split sits 4 px right of the band's left edge.
fn split_x(cx: &mut VisualTestContext) -> Pixels {
  divider(cx).origin.x + px(4.)
}

#[gpui_kit::test]
fn the_split_opens_at_the_width_the_settings_remember(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);
  let service = settings_with_sidebar(380.);
  let (_view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(service, window, cx));
  cx.run_until_parked();

  let band = divider(cx);
  assert_eq!(
    band.origin.x + px(4.),
    px(380.),
    "侧栏宽度来自 settings.json, 而不是写死的 272"
  );
  // `h_flex()` centres its children on the cross axis (AGENTS §3.7): a split group dropped
  // into one without a definite height collapses to content height and the tree draws
  // nothing. The band is `h_full` inside the content panel, so a short band means the panel
  // collapsed.
  let viewport = cx.update(|window, _| window.viewport_size());
  assert!(
    band.size.height > viewport.height - px(100.),
    "分隔线要贯穿整个内容区(标题栏与状态栏之间): {:?} / 窗口高 {:?}",
    band.size.height,
    viewport.height
  );
}

#[gpui_kit::test]
fn dragging_the_divider_moves_the_split_and_remembers_it(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);
  let service = settings_with_sidebar(272.);
  let probe = service.clone();
  let (_view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(service, window, cx));
  cx.run_until_parked();

  let start = split_x(cx);
  assert_eq!(start, px(272.), "默认宽度应沿用旧的固定值");

  // Mid-height of the shell row: below the 36 px title bar, above the status bar.
  let y = px(240.);
  cx.simulate_mouse_move(point(start, y), None::<MouseButton>, Modifiers::default());
  cx.simulate_mouse_down(point(start, y), MouseButton::Left, Modifiers::default());
  // Two moves: the first crosses the drag threshold and turns the press into a split drag,
  // the second is the one the group reads as the new position.
  cx.simulate_mouse_move(
    point(px(300.), y),
    Some(MouseButton::Left),
    Modifiers::default(),
  );
  cx.simulate_mouse_move(
    point(px(360.), y),
    Some(MouseButton::Left),
    Modifiers::default(),
  );
  cx.simulate_mouse_up(point(px(360.), y), MouseButton::Left, Modifiers::default());
  cx.run_until_parked();

  assert_eq!(split_x(cx), px(360.), "拖到 360 后侧栏应停在那里");
  assert_eq!(
    probe.load().sidebar_width,
    360.,
    "松手后要写回设置, 否则下次启动又回到 272"
  );
}

#[gpui_kit::test]
fn the_split_cannot_be_dragged_past_its_limits(cx: &mut gpui_kit::TestAppContext) {
  cx.update(app_ui::init);
  let service = settings_with_sidebar(272.);
  let probe = service.clone();
  let (_view, cx) =
    cx.add_window_view(move |window, cx| AppRoot::with_settings(service, window, cx));
  cx.run_until_parked();

  let start = split_x(cx);
  let y = px(240.);
  cx.simulate_mouse_move(point(start, y), None::<MouseButton>, Modifiers::default());
  cx.simulate_mouse_down(point(start, y), MouseButton::Left, Modifiers::default());
  // Far past the ceiling: the tree must stay subordinate to the work area. Two moves again:
  // the first is the one that creates the drag (and stops propagating), the second is the
  // position the group reads.
  cx.simulate_mouse_move(
    point(px(700.), y),
    Some(MouseButton::Left),
    Modifiers::default(),
  );
  cx.simulate_mouse_move(
    point(px(700.), y),
    Some(MouseButton::Left),
    Modifiers::default(),
  );
  cx.simulate_mouse_up(point(px(700.), y), MouseButton::Left, Modifiers::default());
  cx.run_until_parked();

  assert_eq!(
    probe.load().sidebar_width,
    app_ui::state::SIDEBAR_MAX_WIDTH,
    "拖过头时要停在侧栏上限, 而不是把工作区挤没"
  );
}
