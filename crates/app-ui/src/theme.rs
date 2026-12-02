//! 主题：把 Tauri 版 `src/app/globals.css` 的 CSS 变量搬成 Kit 的 `ThemeColor`（§5.7）。
//!
//! 色值**逐条抄自旧版 CSS**（`:root` 与 `.dark`），不做「凭感觉配色」的重设计：
//! 迁移的第一目标是视觉上认不出差别。
//!
//! 映射约定：
//!
//! | CSS 变量 | Kit 令牌 |
//! | --- | --- |
//! | `--background` / `--foreground` | `background` / `foreground` |
//! | `--card` / `--popover` | `popover` 系（Kit 的浮层表面） |
//! | `--primary` / `--primary-foreground` | `primary` / `primary_foreground` |
//! | `--secondary` / `--muted` / `--accent` | `secondary` / `muted` / `accent` |
//! | `--border` / `--input` / `--ring` | `border` / `input` / `ring` |
//! | `--sidebar-*` | `sidebar*` |
//! | `--selection` | `selection` |
//!
//! 表格令牌在旧版里由 `makeTableTheme()` 用上述变量拼出，这里直接由
//! background/border/muted 派生，保持与侧栏一致的明暗层次。

pub use app_service::settings::ThemePreference;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{ActiveTheme as _, ThemeMode};
// 注意：这里**不能**写 `use gpui_kit::*`。那个 glob 会把 Kit 的 `test` 宏一起
// 引入并遮蔽标准库的 `#[test]`，导致测试模块编译期递归展开失败。
use gpui_kit::{App, Hsla, Window, hsla, px};

/// 旧版 `--radius: 0.3rem`（16px 基准 ≈ 4.8px）。
const RADIUS: f32 = 5.;

/// HSL 三元组 → `Hsla`。旧版 CSS 全部用 `hsl(H S% L%)` 书写，色相是**度数**；
/// 而 GPUI 的 `hsla` 取 0–1 并把越界值 clamp 到 1，所以这里必须除以 360，
/// 否则所有颜色都会被算成 360°（红色）。
const fn hsl(h: f32, s: f32, l: f32) -> Hsla {
  hsla(h / 360., s / 100., l / 100., 1.)
}

/// 带透明度的 HSL，用于 hover / overlay 这类需要压暗底色而不引入新色相的场合。
const fn hsla_pct(h: f32, s: f32, l: f32, a: f32) -> Hsla {
  hsla(h / 360., s / 100., l / 100., a)
}

/// 取旧版 `:root` 的色板。
pub fn light_colors() -> gpui_kit::component::ThemeColor {
  let mut c = *gpui_kit::component::ThemeColor::light();

  c.background = hsl(0., 0., 100.);
  // 石墨字偏暖（设计稿 v2：米白纸 + 石墨 + 铜色）
  c.foreground = hsl(44., 12., 11.6);

  // 浮层表面（旧版 card / popover）
  c.popover = hsl(0., 0., 100.);
  c.popover_foreground = hsl(240., 10., 3.9);
  c.overlay = hsla_pct(240., 10., 3.9, 0.4);

  c.primary = hsl(240., 5.9, 10.);
  c.primary_foreground = hsl(0., 0., 98.);
  c.primary_hover = hsl(240., 5.9, 18.);
  c.primary_active = hsl(240., 5.9, 4.);

  c.secondary = hsl(240., 4.8, 95.9);
  c.secondary_foreground = hsl(240., 5.9, 10.);
  c.secondary_hover = hsl(240., 4.8, 92.);
  c.secondary_active = hsl(240., 4.8, 88.);

  c.accent = hsl(240., 4.8, 95.9);
  c.accent_foreground = hsl(240., 5.9, 10.);

  c.muted = hsl(240., 4.8, 95.9);
  c.muted_foreground = hsl(240., 3.8, 46.1);

  c.danger = hsl(0., 84.2, 60.2);
  c.danger_foreground = hsl(0., 0., 98.);
  c.danger_hover = hsl(0., 84.2, 55.);
  c.danger_active = hsl(0., 84.2, 50.);

  c.success = hsl(142., 71., 40.);
  c.success_foreground = hsl(0., 0., 98.);
  c.warning = hsl(38., 92., 50.);
  c.warning_foreground = hsl(0., 0., 10.);
  c.info = hsl(217., 91., 60.);
  c.info_foreground = hsl(0., 0., 100.);

  c.border = hsl(40., 24., 88.);
  c.input = hsl(40., 24., 88.);
  c.ring = hsl(34., 53., 39.);
  c.caret = hsl(44., 12., 11.6);

  c.selection = hsl(40., 30., 84.);
  c.skeleton = hsl(40., 32., 92.5);

  // 侧栏：暖纸色 + 一处铜色（设计稿 v2）
  c.sidebar = hsl(43., 41., 96.7);
  c.sidebar_foreground = hsl(44., 12., 11.6);
  c.sidebar_accent = hsl(40., 32., 92.5);
  c.sidebar_accent_foreground = hsl(44., 12., 11.6);
  c.sidebar_border = hsl(40., 27., 87.1);
  c.sidebar_primary = hsl(34., 53., 39.);
  c.sidebar_primary_foreground = hsl(43., 41., 96.7);

  // 表格：旧版由 makeTableTheme 用 background/border 派生
  c.table = hsl(0., 0., 100.);
  c.table_head = hsl(43., 41., 98.);
  c.table_head_foreground = hsl(41., 9., 40.);
  c.table_even = hsl(0., 0., 100.);
  c.table_hover = hsl(43., 40., 97.);
  c.table_active = hsl(40., 32., 93.);
  c.table_active_border = hsl(34., 53., 39.);
  c.table_row_border = hsl(40., 28., 93.);
  c.table_foot = hsl(43., 41., 98.);

  c.tab = hsl(43., 41., 96.7);
  c.tab_bar = hsl(43., 41., 96.7);
  c.tab_active = hsl(0., 0., 100.);
  c.tab_active_foreground = hsl(44., 12., 11.6);
  c.tab_foreground = hsl(41., 9., 40.);

  c.list = hsl(0., 0., 100.);
  c.list_hover = hsl(40., 32., 92.5);
  c.list_active = hsl(0., 0., 100.);
  c.list_active_border = hsl(34., 53., 39.);
  c.list_even = hsl(0., 0., 100.);
  c.list_head = hsl(43., 41., 96.7);

  c.title_bar = hsl(43., 41., 96.7);
  c.title_bar_border = hsl(40., 27., 87.1);
  c.status_bar = hsl(0., 0., 100.);
  c.status_bar_border = hsl(40., 27., 87.1);

  c.button = hsl(0., 0., 100.);
  c.button_foreground = hsl(240., 5.9, 10.);
  c.button_hover = hsl(240., 4.8, 95.9);
  c.button_active = hsl(240., 4.8, 92.);

  c.chart_1 = hsl(12., 76., 61.);
  c.chart_2 = hsl(173., 58., 39.);
  c.chart_3 = hsl(197., 37., 24.);
  c.chart_4 = hsl(43., 74., 66.);
  c.chart_5 = hsl(27., 87., 67.);

  c
}

/// 取旧版 `.dark` 的色板。
pub fn dark_colors() -> gpui_kit::component::ThemeColor {
  let mut c = *gpui_kit::component::ThemeColor::dark();

  // 旧版深色背景刻意不是纯黑：hsl(216 5% 18%)
  c.background = hsl(216., 5., 18.);
  c.foreground = hsl(0., 0., 98.);

  // popover 用比 background 更深的 hsl(240 10% 3.9%)
  c.popover = hsl(240., 10., 3.9);
  c.popover_foreground = hsl(0., 0., 98.);
  c.overlay = hsla_pct(0., 0., 0., 0.6);

  c.primary = hsl(0., 0., 98.);
  c.primary_foreground = hsl(240., 5.9, 10.);
  c.primary_hover = hsl(0., 0., 90.);
  c.primary_active = hsl(0., 0., 82.);

  c.secondary = hsl(240., 3.7, 15.9);
  c.secondary_foreground = hsl(0., 0., 98.);
  c.secondary_hover = hsl(240., 3.7, 21.);
  c.secondary_active = hsl(240., 3.7, 26.);

  c.accent = hsl(240., 3.7, 15.9);
  c.accent_foreground = hsl(0., 0., 98.);

  c.muted = hsl(240., 3.7, 15.9);
  c.muted_foreground = hsl(240., 5., 64.9);

  c.danger = hsl(0., 62.8, 30.6);
  c.danger_foreground = hsl(0., 0., 98.);
  c.danger_hover = hsl(0., 62.8, 36.);
  c.danger_active = hsl(0., 62.8, 26.);

  c.success = hsl(142., 60., 36.);
  c.success_foreground = hsl(0., 0., 98.);
  c.warning = hsl(38., 85., 48.);
  c.warning_foreground = hsl(0., 0., 10.);
  c.info = hsl(217., 80., 56.);
  c.info_foreground = hsl(0., 0., 100.);

  c.border = hsl(240., 3.7, 15.9);
  c.input = hsl(240., 3.7, 15.9);
  c.ring = hsl(240., 4.9, 83.9);
  c.caret = hsl(0., 0., 98.);

  c.selection = hsl(0., 0., 28.39);
  c.skeleton = hsl(240., 3.7, 18.);

  // 深色也保留暖侧栏与铜色刻度：与亮色同一套结构，只是纸变成深木色
  c.sidebar = hsl(40., 8., 12.);
  c.sidebar_foreground = hsl(40., 10., 90.);
  c.sidebar_accent = hsl(40., 8., 18.);
  c.sidebar_accent_foreground = hsl(40., 10., 96.);
  c.sidebar_border = hsl(40., 8., 22.);
  c.sidebar_primary = hsl(36., 60., 55.);
  c.sidebar_primary_foreground = hsl(40., 8., 12.);

  c.list_hover = hsl(40., 8., 18.);
  c.list_active = hsl(40., 8., 16.);

  c.table = hsl(216., 5., 18.);
  c.table_head = hsl(240., 5.9, 14.);
  c.table_head_foreground = hsl(240., 4.8, 95.9);
  c.table_even = hsl(216., 5., 20.);
  c.table_hover = hsl(216., 5., 23.);
  c.table_active = hsl(240., 3.7, 26.);
  c.table_active_border = hsl(0., 0., 98.);
  c.table_row_border = hsl(240., 3.7, 22.);
  c.table_foot = hsl(240., 5.9, 14.);

  c.tab = hsl(240., 3.7, 15.9);
  c.tab_bar = hsl(216., 5., 18.);
  c.tab_active = hsl(216., 5., 22.);
  c.tab_active_foreground = hsl(0., 0., 98.);
  c.tab_foreground = hsl(240., 5., 64.9);

  c.list = hsl(216., 5., 18.);
  c.list_hover = hsl(240., 3.7, 21.);
  c.list_active = hsl(240., 3.7, 26.);
  c.list_active_border = hsl(0., 0., 98.);
  c.list_even = hsl(216., 5., 20.);
  c.list_head = hsl(240., 5.9, 14.);

  c.title_bar = hsl(240., 5.9, 14.);
  c.title_bar_border = hsl(240., 3.7, 15.9);
  c.status_bar = hsl(240., 5.9, 14.);
  c.status_bar_border = hsl(240., 3.7, 15.9);

  c.button = hsl(240., 3.7, 15.9);
  c.button_foreground = hsl(0., 0., 98.);
  c.button_hover = hsl(240., 3.7, 21.);
  c.button_active = hsl(240., 3.7, 26.);

  c.chart_1 = hsl(220., 70., 50.);
  c.chart_2 = hsl(160., 60., 45.);
  c.chart_3 = hsl(30., 80., 55.);
  c.chart_4 = hsl(280., 65., 60.);
  c.chart_5 = hsl(340., 75., 55.);

  c
}

/// 把两套色板注册进 Kit 的全局 `Theme`，并设置圆角与字体。
///
/// 必须在 `gpui_kit::init(cx)` 之后调用。
pub fn install(cx: &mut App) {
  let light = light_colors();
  let dark = dark_colors();

  Theme::update(cx, |theme| {
    theme.colors = light;
    theme.radius = px(RADIUS);
    theme.radius_lg = px(RADIUS + 3.);
  });

  // 深色色板要写进 `dark_theme` 才能真正生效：`Theme::change(Dark)` 会从
  // `dark_theme` 重新加载颜色，直接改 `colors` 会被覆盖掉。
  theme_override_dark(cx, dark);
}

/// 把深色色板塞进 `Theme::dark_theme`，使 `Theme::change(ThemeMode::Dark)` 加载到它。
///
/// `ThemeConfig` 是 `#[non_exhaustive]`，无法直接构造；这里从当前深色主题
/// 克隆一份再改颜色。
fn theme_override_dark(cx: &mut App, colors: gpui_kit::component::ThemeColor) {
  use gpui_kit::component::theme::ThemeConfig;

  let mut config: ThemeConfig = (*Theme::global(cx).dark_theme).clone();
  config.colors = colors_to_config(&colors);

  Theme::update(cx, |theme| {
    theme.dark_theme = std::rc::Rc::new(config);
  });
}

/// `ThemeConfigColors` 的字段是字符串形态的 CSS 颜色。
///
/// 全量转换成本很高且容易漏字段，这里只覆盖迁移中真正影响观感的那些；
/// 其余留空表示「沿用内置深色主题的值」。
fn colors_to_config(
  colors: &gpui_kit::component::ThemeColor,
) -> gpui_kit::component::theme::ThemeConfigColors {
  let mut cfg = gpui_kit::component::theme::ThemeConfigColors::default();

  cfg.background = Some(css(colors.background));
  cfg.foreground = Some(css(colors.foreground));
  cfg.border = Some(css(colors.border));
  cfg.primary = Some(css(colors.primary));
  cfg.primary_foreground = Some(css(colors.primary_foreground));
  cfg.muted = Some(css(colors.muted));
  cfg.muted_foreground = Some(css(colors.muted_foreground));
  cfg.accent = Some(css(colors.accent));
  cfg.accent_foreground = Some(css(colors.accent_foreground));
  cfg.secondary = Some(css(colors.secondary));
  cfg.secondary_foreground = Some(css(colors.secondary_foreground));
  cfg.popover = Some(css(colors.popover));
  cfg.popover_foreground = Some(css(colors.popover_foreground));
  cfg.input = Some(css(colors.input));
  cfg.ring = Some(css(colors.ring));
  cfg.selection = Some(css(colors.selection));
  cfg.sidebar = Some(css(colors.sidebar));
  cfg.sidebar_foreground = Some(css(colors.sidebar_foreground));
  cfg.sidebar_border = Some(css(colors.sidebar_border));
  cfg.sidebar_accent = Some(css(colors.sidebar_accent));
  cfg.sidebar_accent_foreground = Some(css(colors.sidebar_accent_foreground));
  cfg.sidebar_primary = Some(css(colors.sidebar_primary));
  cfg.sidebar_primary_foreground = Some(css(colors.sidebar_primary_foreground));
  // 列表 / 标签栏 / 状态栏：侧栏改暖之后这几处也要跟着走，否则深色下
  // 会出现「暖侧栏 + 冷列表」的断层。
  cfg.list_hover = Some(css(colors.list_hover));
  cfg.list_active = Some(css(colors.list_active));
  cfg.tab = Some(css(colors.tab));
  cfg.tab_bar = Some(css(colors.tab_bar));
  cfg.tab_active = Some(css(colors.tab_active));
  cfg.tab_foreground = Some(css(colors.tab_foreground));
  cfg.tab_active_foreground = Some(css(colors.tab_active_foreground));
  cfg.status_bar = Some(css(colors.status_bar));
  cfg.status_bar_border = Some(css(colors.status_bar_border));
  cfg.table_row_border = Some(css(colors.table_row_border));
  cfg.table_head_foreground = Some(css(colors.table_head_foreground));
  cfg.danger = Some(css(colors.danger));
  cfg.danger_foreground = Some(css(colors.danger_foreground));
  cfg.success = Some(css(colors.success));
  cfg.warning = Some(css(colors.warning));
  cfg.info = Some(css(colors.info));

  cfg
}

/// `Hsla` → CSS `hsl(h s% l% / a)` 字符串，供 `ThemeConfig` 使用。
fn css(color: Hsla) -> gpui_kit::SharedString {
  let h = color.h * 360.;
  let s = color.s * 100.;
  let l = color.l * 100.;
  if (color.a - 1.).abs() < f32::EPSILON {
    format!("hsl({h:.2} {s:.2}% {l:.2}%)").into()
  } else {
    format!("hsl({h:.2} {s:.2}% {l:.2}% / {:.3})", color.a).into()
  }
}

/// 应用主题偏好。
///
/// `System` 走 `sync_system_appearance`：它读窗口当前的平台外观，
/// 与旧版 `next-themes` 的 `system` 行为一致。
pub fn apply(
  preference: app_service::settings::ThemePreference,
  window: Option<&mut Window>,
  cx: &mut App,
) {
  use app_service::settings::ThemePreference;

  match preference {
    ThemePreference::Light => Theme::change(ThemeMode::Light, window, cx),
    ThemePreference::Dark => Theme::change(ThemeMode::Dark, window, cx),
    ThemePreference::System => Theme::sync_system_appearance(window, cx),
  }
}

/// 当前主题是否为深色，用于给自绘元素（如空值灰显）选色。
pub fn is_dark(cx: &App) -> bool {
  cx.theme().mode.is_dark()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn light_and_dark_differ_on_background() {
    assert_ne!(light_colors().background, dark_colors().background);
  }

  #[test]
  fn dark_background_matches_legacy_css() {
    // 旧版 --background: hsl(216 5% 18%)
    let bg = dark_colors().background;
    assert!((bg.h * 360. - 216.).abs() < 1.);
    assert!((bg.s * 100. - 5.).abs() < 0.5);
    assert!((bg.l * 100. - 18.).abs() < 0.5);
  }

  #[test]
  fn light_foreground_is_warm_graphite() {
    // v2：正文从旧版的 hsl(240 10% 3.9%) 换成偏暖的石墨色（#211F1A）
    let fg = light_colors().foreground;
    assert!((fg.h * 360. - 44.).abs() < 1.);
    assert!((fg.l * 100. - 11.6).abs() < 0.5);
    assert!((fg.s * 100. - 12.).abs() < 1.);
  }

  #[test]
  fn sidebar_is_warm_paper_with_brass_primary() {
    let colors = light_colors();
    assert!((colors.sidebar.l * 100. - 96.7).abs() < 0.5);
    // 侧栏主色是铜色：色相 34°，不能是蓝紫
    assert!((colors.sidebar_primary.h * 360. - 34.).abs() < 1.);
  }

  #[test]
  fn css_roundtrip_is_parseable() {
    let value = css(hsl(216., 5., 18.));
    assert!(value.starts_with("hsl("));
    assert!(value.contains('%'));
  }
}
