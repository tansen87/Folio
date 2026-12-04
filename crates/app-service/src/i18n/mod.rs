//! Language resolution for the UI (design `docs/design/0006_i18n.html`).
//!
//! Two things live here, and they stay separate:
//!
//! - [`Locale`] is the **resolved** language of the current window. Every render passes it in.
//! - [`LanguagePreference`] is what the user picked, persisted in `settings.json`. `System`
//!   is resolved once at startup and not polled afterwards: no platform here reports a
//!   runtime language change, and re-reading the OS on every frame would be worse than
//!   asking the user to restart.
//!
//! **No global locale.** A process-wide `set_locale` (what `rust-i18n` / `fluent` do) makes
//! `cargo test` runs order-dependent and leaks between windows. `AppState.locale` is the
//! single owner, and the catalogue is a pure function of `(Locale, Text)`.
//!
//! The catalogue is an enum plus two exhaustive `match` arms rather than resource files:
//! a missing translation then fails to **compile** instead of surfacing as a raw key in the
//! UI. Text with arguments is not a placeholder table but a function in [`format`], because
//! Chinese and English disagree about word order (`第 1-500 行 · 共 1204 行` vs
//! `1–500 of 1,204`) and the argument types are then checked by the compiler too.

use serde::{Deserialize, Serialize};

pub mod format;
pub mod text;

pub use text::Text;

/// Resolved UI language. `En` is the fallback for anything unrecognised.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Locale {
  ZhHans,
  #[default]
  En,
}

impl Locale {
  /// Map a BCP 47 tag onto the two supported languages.
  ///
  /// Every `zh-*` tag resolves to Simplified, including `zh-TW` / `zh-Hant`: only one Chinese
  /// is shipped, and Simplified is of more use to a Traditional reader than English is.
  pub fn from_tag(tag: &str) -> Self {
    if tag.to_ascii_lowercase().starts_with("zh") {
      Self::ZhHans
    } else {
      Self::En
    }
  }

  /// Read the platform language. Called once, at startup.
  pub fn detect() -> Self {
    sys_locale::get_locale()
      .map(|tag| Self::from_tag(&tag))
      .unwrap_or_default()
  }

  /// Text for a key.
  ///
  /// Exists so call sites read `locale.text(Text::Open)` instead of reaching into the
  /// catalogue module.
  pub fn text(self, key: Text) -> &'static str {
    key.get(self)
  }

  /// The language's own name, as listed in the language menu.
  ///
  /// Endonyms are never translated: someone who landed in the wrong language has to be able
  /// to recognise their own entry in the list.
  pub fn endonym(self) -> &'static str {
    match self {
      Self::ZhHans => "简体中文",
      Self::En => "English",
    }
  }
}

/// What the user chose. `System` is a *method*, not a third language.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePreference {
  #[default]
  System,
  ZhHans,
  En,
}

impl LanguagePreference {
  /// Resolve against the platform. Only for startup and for an explicit switch.
  pub fn resolve(self) -> Locale {
    match self {
      Self::System => Locale::detect(),
      Self::ZhHans => Locale::ZhHans,
      Self::En => Locale::En,
    }
  }

  /// Resolve against a tag supplied by the caller.
  ///
  /// Tests use this so they never read the machine's real language, and a caller that already
  /// read the tag once does not pay for a second platform call.
  pub fn resolve_with(self, system_tag: &str) -> Locale {
    match self {
      Self::System => Locale::from_tag(system_tag),
      Self::ZhHans => Locale::ZhHans,
      Self::En => Locale::En,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn chinese_tags_resolve_to_simplified() {
    for tag in [
      "zh",
      "zh-CN",
      "zh-Hans-CN",
      "zh-SG",
      "zh-TW",
      "zh-HK",
      "zh-Hant",
    ] {
      assert_eq!(Locale::from_tag(tag), Locale::ZhHans, "tag = {tag}");
    }
  }

  #[test]
  fn everything_else_falls_back_to_english() {
    for tag in ["en-US", "en-GB", "en", "ja-JP", "de-DE", "", "not a tag"] {
      assert_eq!(Locale::from_tag(tag), Locale::En, "tag = {tag}");
    }
  }

  #[test]
  fn system_preference_uses_the_supplied_tag() {
    assert_eq!(
      LanguagePreference::System.resolve_with("zh-CN"),
      Locale::ZhHans
    );
    assert_eq!(LanguagePreference::System.resolve_with("en-US"), Locale::En);
    // An explicit choice ignores the system entirely.
    assert_eq!(
      LanguagePreference::ZhHans.resolve_with("en-US"),
      Locale::ZhHans
    );
    assert_eq!(LanguagePreference::En.resolve_with("zh-CN"), Locale::En);
  }

  #[test]
  fn default_preference_is_system() {
    assert_eq!(LanguagePreference::default(), LanguagePreference::System);
  }

  #[test]
  fn endonyms_are_the_languages_own_names() {
    assert_eq!(Locale::ZhHans.endonym(), "简体中文");
    assert_eq!(Locale::En.endonym(), "English");
  }
}
