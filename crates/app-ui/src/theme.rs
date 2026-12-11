//! Theme: the Tauri version's `src/app/globals.css` variables mapped onto Kit's `ThemeColor` (§5.7).
//!
//! Every colour is **copied from the old CSS** (`:root` and `.dark`) one by one; no "redesign by
//! feel": the first goal of the port is that nobody can tell the difference.
//!
//! Mapping:
//!
//! | CSS variable | Kit token |
//! | --- | --- |
//! | `--background` / `--foreground` | `background` / `foreground` |
//! | `--card` / `--popover` | the `popover` family (Kit's overlay surface) |
//! | `--primary` / `--primary-foreground` | `primary` / `primary_foreground` |
//! | `--secondary` / `--muted` / `--accent` | `secondary` / `muted` / `accent` |
//! | `--border` / `--input` / `--ring` | `border` / `input` / `ring` |
//! | `--sidebar-*` | `sidebar*` |
//! | `--selection` | `selection` |
//!
//! Table tokens came from `makeTableTheme()` in the old build; here they are derived from
//! background/border/muted so the table keeps the same light-dark layering as the sidebar.

pub use app_service::settings::ThemePreference;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{ActiveTheme as _, ThemeMode};
// Note: **no** `use gpui_kit::*` here. That glob also imports Kit's `test` macro and shadows
// the std `#[test]`, which makes the test module recurse at compile time.
use gpui_kit::{App, Hsla, Window, hsla, px};

/// The old `--radius: 0.3rem` (≈ 4.8px at a 16px base).
const RADIUS: f32 = 5.;

/// HSL triple -> `Hsla`. The old CSS writes `hsl(H S% L%)` with the hue in **degrees**,
/// while GPUI's `hsla` takes 0-1 and clamps out-of-range values, so the hue must be divided
/// by 360 - otherwise every colour computes as 360° (red).
const fn hsl(h: f32, s: f32, l: f32) -> Hsla {
  hsla(h / 360., s / 100., l / 100., 1.)
}

/// HSL with alpha, for hover / overlay cases that darken the surface without a new hue.
const fn hsla_pct(h: f32, s: f32, l: f32, a: f32) -> Hsla {
  hsla(h / 360., s / 100., l / 100., a)
}

/// Palette of the old `:root`.
pub fn light_colors() -> gpui_kit::component::ThemeColor {
  let mut c = *gpui_kit::component::ThemeColor::light();

  c.background = hsl(0., 0., 100.);
  // Warm graphite text (design v2: paper white + graphite + brass)
  c.foreground = hsl(44., 12., 11.6);

  // Overlay surface (the old card / popover)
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

  // Sidebar: warm paper plus one brass accent (design v2)
  c.sidebar = hsl(43., 41., 96.7);
  c.sidebar_foreground = hsl(44., 12., 11.6);
  c.sidebar_accent = hsl(40., 32., 92.5);
  c.sidebar_accent_foreground = hsl(44., 12., 11.6);
  c.sidebar_border = hsl(40., 27., 87.1);
  c.sidebar_primary = hsl(34., 53., 39.);
  c.sidebar_primary_foreground = hsl(43., 41., 96.7);

  // Table: derived from background/border in the old `makeTableTheme`
  c.table = hsl(0., 0., 100.);
  c.table_head = hsl(43., 41., 98.);
  c.table_head_foreground = hsl(41., 9., 40.);
  c.table_even = hsl(0., 0., 100.);
  c.table_hover = hsl(43., 40., 97.);
  // Kit's own cell selection is switched off: it paints the cell it *thinks* is selected as a
  // full-cover overlay above the text, which cannot express a block and keeps drawing a box
  // around the last-clicked cell after a row/column/page selection. `data_grid` owns the whole
  // rectangle instead - see `selection_fill` below.
  c.table_active = Hsla::transparent_black();
  c.table_active_border = Hsla::transparent_black();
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

/// Palette of the old `.dark`.
pub fn dark_colors() -> gpui_kit::component::ThemeColor {
  let mut c = *gpui_kit::component::ThemeColor::dark();

  // The old dark background is deliberately not pure black: hsl(216 5% 18%)
  c.background = hsl(216., 5., 18.);
  c.foreground = hsl(0., 0., 98.);

  // popover is deeper than background: hsl(240 10% 3.9%)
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

  // Dark keeps the warm sidebar and brass tick too: same structure, paper turned dark wood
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
  // Same rule as the light palette: Kit's above-the-text overlay is off, the grid paints its
  // own rectangle below the text.
  c.table_active = Hsla::transparent_black();
  c.table_active_border = Hsla::transparent_black();
  c.table_row_border = hsl(240., 3.7, 22.);
  c.table_foot = hsl(240., 5.9, 14.);

  // Tab strip follows the paper step, not a cold grey: `tab` used to be hsl(240 3.7% 16%)
  // while the canvas is hsl(216 5% 18%), which left a visible colour-temperature seam
  // between the strip and the content. Active tab = background so it merges into the view.
  c.tab = hsl(40., 8., 12.);
  c.tab_bar = hsl(40., 8., 12.);
  c.tab_active = hsl(216., 5., 18.);
  c.tab_active_foreground = hsl(40., 10., 96.);
  c.tab_foreground = hsl(40., 8., 62.);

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

/// Register both palettes in Kit's global `Theme`, and set radius and font.
///
/// Must run after `gpui_kit::init(cx)`.
pub fn install(cx: &mut App) {
  let light = light_colors();
  let dark = dark_colors();

  Theme::update(cx, |theme| {
    theme.colors = light;
    theme.radius = px(RADIUS);
    theme.radius_lg = px(RADIUS + 3.);
    // Components read the color *tokens* (tab bar, buttons), which are derived from
    // `colors` when the theme is built. Mutating `colors` alone leaves them holding the
    // built-in palette, so the tab bar keeps its default grey.
    theme.tokens = gpui_kit::component::theme::ThemeTokens::from(&theme.colors);
  });

  // The dark palette must go into `dark_theme` to take effect: `Theme::change(Dark)` reloads
  // colours from there, so mutating `colors` directly gets overwritten.
  theme_override_dark(cx, dark);
}

/// Put the dark palette into `Theme::dark_theme` so `Theme::change(ThemeMode::Dark)` loads it.
///
/// `ThemeConfig` is `#[non_exhaustive]` and cannot be built directly; clone the current dark
/// theme and override its colours instead.
fn theme_override_dark(cx: &mut App, colors: gpui_kit::component::ThemeColor) {
  use gpui_kit::component::theme::ThemeConfig;

  let mut config: ThemeConfig = (*Theme::global(cx).dark_theme).clone();
  config.colors = colors_to_config(&colors);

  Theme::update(cx, |theme| {
    theme.dark_theme = std::rc::Rc::new(config);
  });
}

/// `ThemeConfigColors` fields are CSS colour strings.
///
/// Full conversion is expensive and easy to get wrong field by field, so only the ones that
/// visibly matter are set; leaving a field empty keeps the built-in dark theme value.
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
  // List / tab bar / status bar: they must follow the warm sidebar, otherwise the dark theme
  // shows a "warm sidebar, cold list" seam.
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

/// `Hsla` -> `#RRGGBB` / `#RRGGBBAA`, for `ThemeConfig`.
///
/// `try_parse_color` only accepts hex and named colours; `hsl(...)` strings are rejected and
/// the field silently falls back to the default theme, so the dark palette must be hex here.
fn css(color: Hsla) -> gpui_kit::SharedString {
  let rgba = color.to_rgb();
  let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
  let (r, g, b, a) = (
    channel(rgba.r),
    channel(rgba.g),
    channel(rgba.b),
    channel(rgba.a),
  );
  if a == 255 {
    format!("#{r:02X}{g:02X}{b:02X}").into()
  } else {
    format!("#{r:02X}{g:02X}{b:02X}{a:02X}").into()
  }
}

/// Apply a theme preference.
///
/// `System` goes through `sync_system_appearance`, which reads the window's platform
/// appearance - the same behaviour as `system` in the old `next-themes` setup.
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

  // `Theme::change` loads the mode's `ThemeConfig`, which only carries the fields we put in
  // `colors_to_config`. Re-apply the typed palette afterwards so every token (tab bar, table,
  // buttons, scrollbars) comes from `light_colors()` / `dark_colors()`, not from Kit defaults.
  let palette = if is_dark(cx) {
    dark_colors()
  } else {
    light_colors()
  };
  Theme::update(cx, |theme| {
    theme.colors = palette;
    theme.radius = px(RADIUS);
    theme.radius_lg = px(RADIUS + 3.);
    theme.tokens = gpui_kit::component::theme::ThemeTokens::from(&theme.colors);
  });
}

/// Whether the current theme is dark; used to pick colours for hand-drawn elements (e.g. null cells).
pub fn is_dark(cx: &App) -> bool {
  cx.theme().mode.is_dark()
}

/// The brass accent, as ink: the 2×14 tick that marks "you are here" (active source in the
/// tree, active tab, cursor line in the editor), plus the running clock.
///
/// `ThemeColor` has no dedicated accent field, and `ring` is brass in light but cold in dark,
/// so the sidebar's primary (brass in both palettes) is the only stable source.
pub fn marker(cx: &App) -> Hsla {
  cx.theme().sidebar_primary
}

/// The run button's fill: one brass, identical in both palettes.
///
/// `primary` is the *polarity* of a theme (near-black on paper, near-white on dark wood), so the
/// single filled control in the app changed temperature with the theme and, in dark, read as a
/// white slab. The action colour is deliberately a constant instead - the same brass as the
/// "you are here" tick (`hsl(34 53% 39%)`, `#986A2F`) with white ink, which stays warm and
/// legible on white paper and on the dark canvas alike.
const ACTION_FILL: Hsla = hsl(34., 53., 39.);

/// One step lighter, so hover reads as "lit up" rather than "pressed" on a saturated fill.
const ACTION_FILL_HOVER: Hsla = hsl(34., 56., 46.);

/// Ink on the brass fill. Not `primary_foreground`: that one flips to near-black in dark.
const ACTION_INK: Hsla = hsl(0., 0., 100.);

/// Fill of the primary action button (see `ACTION_FILL`).
pub fn action_fill() -> Hsla {
  ACTION_FILL
}

/// Hover fill of the primary action button.
pub fn action_fill_hover() -> Hsla {
  ACTION_FILL_HOVER
}

/// Label / icon colour on top of [`action_fill`].
pub fn action_foreground() -> Hsla {
  ACTION_INK
}

/// Fill under a selected block of grid cells - the whole visual signal.
///
/// A wash, not a surface: it is painted below the text and can cover a whole page, so it has to
/// stay light enough that the grid still reads as paper. There is deliberately **no frame**: the
/// wash is unambiguous on its own (what every desktop grid does), and a 1 px brass rectangle
/// around every clicked cell or dragged block was a second edge competing with the table's own
/// header band and row rules - the interface has one brass accent for "you are here" (the tree
/// tick, the active tab), not one for every gesture.
///
/// Dark needs more alpha for the same read, because the same brass over a dark canvas
/// disappears faster than over white.
pub fn selection_fill(cx: &App) -> Hsla {
  let alpha = if is_dark(cx) { 0.16 } else { 0.1 };
  marker(cx).opacity(alpha)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn light_and_dark_differ_on_background() {
    assert_ne!(light_colors().background, dark_colors().background);
  }

  /// Kit's own cell selection must be invisible.
  ///
  /// `table/state.rs` wraps every cell in `.child(measure_render_td(..)).when(is_cell_selected,
  /// |this| this.child(div().absolute().inset_0().bg(table_active).border_1()
  /// .border_color(table_active_border)))` - an overlay painted **above** the cell's text, for
  /// one cell only. Folio's grid paints its own rectangle below the text (a block, with one
  /// perimeter), so Kit's version has to stay invisible: a fill doubles the wash on the anchor
  /// cell, and the border leaves a stray brass box on the last-clicked cell after the user
  /// selects a whole row, column or page.
  #[test]
  fn kit_cell_overlay_is_switched_off() {
    for (name, colors) in [("light", light_colors()), ("dark", dark_colors())] {
      assert_eq!(
        colors.table_active.a, 0.,
        "{name}: table_active 必须完全透明, 否则锚点格会叠出第二层底色"
      );
      assert_eq!(
        colors.table_active_border.a, 0.,
        "{name}: table_active_border 必须完全透明, 否则整列/整页选中后还留着一个孤立的框"
      );
    }
  }

  /// `apply()` re-projects the palette onto `theme.tokens` by hand after `Theme::change`;
  /// check the *live* token, not just the palette constant.
  #[gpui_kit::test]
  fn the_live_tokens_keep_the_kit_overlay_off(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
      // `Theme::change` reads the theme registry global, installed by `app_ui::init`.
      crate::init(cx);
      apply(ThemePreference::Light, None, cx);
      assert_eq!(
        cx.theme().tokens.table_active.color.a,
        0.,
        "重新投影 tokens 时不能把 Kit 的单元格覆盖层放出来"
      );
      assert_eq!(cx.theme().tokens.table_active_border.color.a, 0.);
    });
  }

  /// The grid's own selection: a wash a whole page can live under, with no frame on top.
  #[gpui_kit::test]
  fn the_selection_wash_is_a_tint(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
      crate::init(cx);
      for preference in [ThemePreference::Light, ThemePreference::Dark] {
        apply(preference, None, cx);
        let fill = selection_fill(cx);
        assert!(
          (0.05..=0.2).contains(&fill.a),
          "选区底色要是薄薄一层({:?}): 太淡看不出来, 太浓整页铺上就成了一块色板",
          fill.a
        );
        assert!(
          (fill.h * 360. - marker(cx).h * 360.).abs() < 1.,
          "选区底色必须是那支铜色变的薄罩, 不能自己另开一种颜色"
        );
      }
    });
  }

  #[test]
  fn dark_background_matches_legacy_css() {
    // Old --background: hsl(216 5% 18%)
    let bg = dark_colors().background;
    assert!((bg.h * 360. - 216.).abs() < 1.);
    assert!((bg.s * 100. - 5.).abs() < 0.5);
    assert!((bg.l * 100. - 18.).abs() < 0.5);
  }

  #[test]
  fn light_foreground_is_warm_graphite() {
    // v2: body text moves from the old hsl(240 10% 3.9%) to a warm graphite (#211F1A)
    let fg = light_colors().foreground;
    assert!((fg.h * 360. - 44.).abs() < 1.);
    assert!((fg.l * 100. - 11.6).abs() < 0.5);
    assert!((fg.s * 100. - 12.).abs() < 1.);
  }

  #[test]
  fn sidebar_is_warm_paper_with_brass_primary() {
    let colors = light_colors();
    assert!((colors.sidebar.l * 100. - 96.7).abs() < 0.5);
    // The sidebar accent is brass: hue 34°, definitely not blue-violet
    assert!((colors.sidebar_primary.h * 360. - 34.).abs() < 1.);
  }

  #[test]
  fn css_roundtrip_is_parseable() {
    // `ThemeConfig` goes through `try_parse_color`, which only accepts hex / named colours;
    // an `hsl(...)` string would be rejected and the field would fall back to Kit's default.
    let value = css(hsl(216., 5., 18.));
    assert!(value.starts_with('#'));
    assert!(value.len() == 7 || value.len() == 9);
    assert!(gpui_kit::component::theme::try_parse_color(&value).is_ok());
  }

  #[test]
  fn the_action_brass_is_warm_and_fixed() {
    // The run button is the only filled control. It used `primary`, which flips polarity per
    // theme (near-black on paper, near-white in dark); the fill is now one brass constant so
    // both themes show the same warm button.
    let fill = action_fill();
    assert!(
      (fill.h * 360. - 34.).abs() < 1.,
      "action 底色必须是那支铜色"
    );
    assert_eq!(fill.a, 1., "action 底色不能带透明度");
    assert!(
      action_fill_hover().l > fill.l,
      "hover 要比静止亮一档, 否则在饱和底色上看不出反馈"
    );
    assert_eq!(action_foreground().l, 1., "铜底上的字是白字");
    // Same value regardless of the live theme: the functions take no `cx` on purpose.
    assert_eq!(action_fill(), ACTION_FILL);
  }

  #[test]
  fn active_tab_matches_the_canvas() {
    // The active tab's bottom edge must be invisible against the content below it (design 0004).
    for colors in [light_colors(), dark_colors()] {
      assert_eq!(colors.tab_active, colors.background);
    }
  }

  #[test]
  fn dark_tab_strip_uses_the_warm_paper_step() {
    // Dark used to paint the strip cold (hue 240) over a cold canvas (hue 216) and left a seam.
    let dark = dark_colors();
    assert!((dark.tab_bar.h * 360. - 40.).abs() < 1.);
    assert!((dark.tab_bar.l * 100. - 12.).abs() < 0.5);
    assert_eq!(dark.tab_bar, dark.tab);
  }
}
