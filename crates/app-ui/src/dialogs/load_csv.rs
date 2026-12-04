//! CSV import dialog (P2-5).
//!
//! Replaces the old `LoadCsvDialog.tsx`. The old chain was:
//!
//! ```text
//! form (path / quote / tableName / allVarchar / chunkSize)
//!   → invoke('load_csv')
//!   → csv2duckdb_with_options  (writes a same-named .duckdb in the same dir)
//!   → getDB(new .duckdb)       (frontend re-fetches the structure tree)
//!   → appendDB                 (pushes into dbList)
//! ```
//!
//! Now the first three steps are handled by [`DbService::load_csv`], and the
//! last two reuse the existing "open data source" path (`AppRoot::open_payload`),
//! so no extra command is needed to "refresh and append".
//!
//! Difference from the old version: it allowed `chunkSize` to be empty while
//! the backend treated an empty string as 10,000,000; here it is explicitly
//! "0 / empty = no chunking", a single interpretation.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use app_service::{DbService, LoadCsvOptions};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, Hsla, IntoElement, ParentElement as _, SharedString,
  Styled as _, Window, div, px,
};

use app_service::Text;
use app_service::i18n::Locale;

use crate::state::{AppState, NoticeBody, NoticeLevel};

/// CSV import dialog state.
///
/// Held in the root view rather than recreated per popup: closing and reopening
/// keeps the previous input, and it matches `WindowExt::open_dialog`'s rule that
/// the entity be created before opening.
pub struct LoadCsvDialog {
  path: Entity<InputState>,
  quote: Entity<InputState>,
  table_name: Entity<InputState>,
  chunk_size: Entity<InputState>,
  all_varchar: bool,
  running: bool,
}

impl LoadCsvDialog {
  pub fn new(locale: Locale, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let defaults = LoadCsvOptions::new("");
    Self {
      path: cx
        .new(|cx| InputState::new(window, cx).placeholder(locale.text(Text::CsvPathPlaceholder))),
      quote: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder(locale.text(Text::QuotePlaceholder))
          .default_value(defaults.quote.clone())
      }),
      table_name: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder(locale.text(Text::TableNamePlaceholder))
          .default_value(defaults.table_name.clone())
      }),
      chunk_size: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder(locale.text(Text::ChunkRowsPlaceholder))
          .default_value(
            defaults
              .chunk_size
              .map(|size| size.to_string())
              .unwrap_or_default(),
          )
      }),
      all_varchar: defaults.all_varchar,
      running: false,
    }
  }

  /// Read current form values. A non-numeric chunk size means "no chunking".
  pub fn options(&self, cx: &App) -> LoadCsvOptions {
    LoadCsvOptions {
      path: self.path.read(cx).value().to_string(),
      quote: self.quote.read(cx).value().to_string(),
      table_name: self.table_name.read(cx).value().to_string(),
      all_varchar: self.all_varchar,
      chunk_size: self
        .chunk_size
        .read(cx)
        .value()
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|size| *size > 0),
    }
  }

  pub fn is_running(&self) -> bool {
    self.running
  }

  pub fn set_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
    self
      .path
      .update(cx, |input, cx| input.set_value(path, window, cx));
    cx.notify();
  }
}

/// Open and show the dialog.
///
/// On success `on_done` receives the new `.duckdb` path; the caller opens it,
/// so the tree, column metadata and completion source share one load path.
pub fn open_load_csv(
  state: Entity<LoadCsvDialog>,
  app: Entity<AppState>,
  service: Arc<DbService>,
  window: &mut Window,
  cx: &mut App,
  on_done: impl Fn(&str, &mut App) + 'static,
) {
  /// Callback after a successful import: receives the new `.duckdb` path.
  type Done = Rc<dyn Fn(&str, &mut App)>;
  // Focus once: the builder is `Fn`, so focus the input only on the first build.
  let focus_once = Rc::new(Cell::new(true));
  let on_done: Done = Rc::new(on_done);

  window.open_dialog(cx, move |dialog, window, cx| {
    let locale = app.read(cx).locale;
    if focus_once.replace(false) {
      let path = state.read(cx).path.clone();
      path.update(cx, |input, cx| input.focus(window, cx));
    }

    // Clone handles each frame: the builder is `Fn`, so captures cannot be moved out.
    let s = state.clone();
    let content_state = state.clone();
    let service_for_ok = service.clone();
    let done_for_ok = on_done.clone();
    let app_for_ok = app.clone();
    let running = state.read(cx).running;

    dialog
      .title(locale.text(Text::ImportCsvTitle))
      .w(px(620.))
      .content(move |content, _, cx| {
        let s = &content_state;
        let muted = cx.theme().muted_foreground;
        let preview = duckdb_preview(&s.read(cx).options(cx), locale);
        content
          .child(
            field(muted)
              .child(label(locale.text(Text::CsvPath), muted))
              .child(Input::new(&s.read(cx).path)),
          )
          .child(
            gpui_kit::component::h_flex()
              .gap_4()
              .w_full()
              .child(
                field(muted)
                  .flex_1()
                  .child(label(locale.text(Text::Quote), muted))
                  .child(Input::new(&s.read(cx).quote)),
              )
              .child(
                field(muted)
                  .flex_1()
                  .child(label(locale.text(Text::TableName), muted))
                  .child(Input::new(&s.read(cx).table_name)),
              ),
          )
          .child(
            gpui_kit::component::h_flex()
              .gap_4()
              .w_full()
              .items_end()
              .child(
                field(muted)
                  .flex_1()
                  .child(label(locale.text(Text::ChunkRows), muted))
                  .child(Input::new(&s.read(cx).chunk_size)),
              )
              .child(
                Checkbox::new("all-varchar")
                  .label(locale.text(Text::AllVarchar))
                  .checked(s.read(cx).all_varchar)
                  .on_click({
                    let s = s.clone();
                    move |checked, _, cx| {
                      s.update(cx, |state, cx| {
                        state.all_varchar = *checked;
                        cx.notify();
                      });
                    }
                  }),
              ),
          )
          .child(
            gpui_kit::component::v_flex()
              .gap_1()
              .child(
                div()
                  .text_xs()
                  .text_color(muted)
                  .child(SharedString::from(preview)),
              )
              .when(running, |this| {
                this.child(
                  div()
                    .text_xs()
                    .text_color(muted)
                    .child(locale.text(Text::ImportingWait)),
                )
              }),
          )
      })
      .footer(
        gpui_kit::component::h_flex()
          .w_full()
          .gap_2()
          .justify_end()
          .child(
            Button::new("load-csv-cancel")
              .small()
              .label(locale.text(Text::Cancel))
              .on_click(|_, window, cx| window.close_dialog(cx)),
          )
          .child(
            Button::new("load-csv-ok")
              .small()
              .primary()
              .label(if running {
                locale.text(Text::Importing)
              } else {
                locale.text(Text::StartImport)
              })
              .disabled(running)
              .on_click({
                let s = s.clone();
                let service = service_for_ok.clone();
                let done = done_for_ok.clone();
                let app = app_for_ok.clone();
                move |_, window, cx| {
                  let options = s.read(cx).options(cx);
                  if let Err(err) = options.normalized_path() {
                    app.update(cx, |state, cx| {
                      state.push_error(&err);
                      cx.notify();
                    });
                    return;
                  }

                  s.update(cx, |state, cx| {
                    state.running = true;
                    cx.notify();
                  });
                  window.close_dialog(cx);

                  let service = service.clone();
                  let done = done.clone();
                  let s = s.clone();
                  let app = app.clone();
                  cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| {
                    let result = cx
                      .background_executor()
                      .spawn(async move { pollster::block_on(service.load_csv(options)) })
                      .await;

                    s.update(cx, |state, cx| {
                      state.running = false;
                      cx.notify();
                    });

                    match result {
                      Ok(report) => {
                        log::info!(
                          "CSV 导入完成: table={} duckdb={} elapsed={}ms ({})",
                          report.table_name,
                          report.duckdb_path,
                          report.elapsed_ms,
                          report.message
                        );
                        let path = report.duckdb_path.clone();
                        cx.update(|cx| done(&path, cx));
                      }
                      Err(err) => {
                        log::error!("CSV 导入失败: {err}");
                        app.update(cx, |state, cx| {
                          let locale = state.locale;
                          state.push_notice(
                            NoticeLevel::Error,
                            NoticeBody::failed(Text::CsvImportFailed, &err, locale),
                          );
                          cx.notify();
                        });
                      }
                    }
                  })
                  .detach();
                }
              }),
          ),
      )
  });
}

fn field(color: Hsla) -> gpui_kit::Div {
  let _ = color;
  gpui_kit::component::v_flex().gap_2().w_full()
}

fn label(text: &'static str, color: Hsla) -> impl IntoElement {
  div().text_xs().text_color(color).child(text)
}

/// "Will write to xxx.duckdb" hint. Shows a placeholder when the path is empty.
fn duckdb_preview(options: &LoadCsvOptions, locale: Locale) -> String {
  let path = options.path.trim();
  if path.is_empty() {
    return locale.text(Text::TargetDbSameDir).to_string();
  }
  let path = std::path::Path::new(path);
  locale.target_db(&options.duckdb_path(path).to_string_lossy())
}
