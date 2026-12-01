//! CSV 导入对话框（P2-5）。
//!
//! 替代旧版 `LoadCsvDialog.tsx`。旧链路是：
//!
//! ```text
//! 表单（path / quote / tableName / allVarchar / chunkSize）
//!   → invoke('load_csv')
//!   → csv2duckdb_with_options  （写同目录同名 .duckdb）
//!   → getDB(新 .duckdb)        （前端再拉一次结构树）
//!   → appendDB                 （塞进 dbList）
//! ```
//!
//! 现在前三步由 [`DbService::load_csv`] 承担，后两步复用「打开数据源」的
//! 既有路径（`AppRoot::open_payload`），不需要为「刷新并追加」再写一条命令。
//!
//! 与旧版的差异：旧版 `chunkSize` 允许留空，但后端把空串当 10,000,000；
//! 这里明确成「0 / 留空 = 不切块」，只有一种解释。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use app_service::{DbService, LoadCsvOptions};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, AppContext as _, Context, Entity, Hsla, IntoElement, ParentElement as _, SharedString,
  Styled as _, Window, div, px,
};

/// CSV 导入对话框的状态。
///
/// 持有在根视图里而不是每次弹窗新建：关掉再打开能保留上次的填写内容，
/// 这也符合 `WindowExt::open_dialog` 对「实体应在打开前创建」的要求。
pub struct LoadCsvDialog {
  path: Entity<InputState>,
  quote: Entity<InputState>,
  table_name: Entity<InputState>,
  chunk_size: Entity<InputState>,
  all_varchar: bool,
  running: bool,
}

impl LoadCsvDialog {
  pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let defaults = LoadCsvOptions::new("");
    Self {
      path: cx.new(|cx| InputState::new(window, cx).placeholder("CSV 文件路径")),
      quote: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder("引号字符")
          .default_value(defaults.quote.clone())
      }),
      table_name: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder("目标表名")
          .default_value(defaults.table_name.clone())
      }),
      chunk_size: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder("0 = 不切块")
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

  /// 读取当前表单值。非数字的切块大小按「不切块」处理（旧版同样宽容）。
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

/// 打开展示对话框。
///
/// `on_done` 在导入成功后收到新生成的 `.duckdb` 路径，由调用方打开它
/// （这样树、列元数据、补全素材全部走同一条加载路径）。
pub fn open_load_csv(
  state: Entity<LoadCsvDialog>,
  service: Arc<DbService>,
  window: &mut Window,
  cx: &mut App,
  on_done: impl Fn(&str, &mut App) + 'static,
) {
  /// 导入成功后的回调：参数是新生成的 `.duckdb` 路径。
  type Done = Rc<dyn Fn(&str, &mut App)>;
  // 一次性焦点：builder 是 `Fn`，只在第一次构建时聚焦输入框。
  let focus_once = Rc::new(Cell::new(true));
  let on_done: Done = Rc::new(on_done);

  window.open_dialog(cx, move |dialog, window, cx| {
    if focus_once.replace(false) {
      let path = state.read(cx).path.clone();
      path.update(cx, |input, cx| input.focus(window, cx));
    }

    // 每帧生成一份句柄副本：builder 是 `Fn`，不能把捕获值 move 出闭包。
    let s = state.clone();
    let content_state = state.clone();
    let service_for_ok = service.clone();
    let done_for_ok = on_done.clone();
    let running = state.read(cx).running;

    dialog
      .title("导入 CSV 到 DuckDB")
      .w(px(620.))
      .content(move |content, _, cx| {
        let s = &content_state;
        let muted = cx.theme().muted_foreground;
        let preview = duckdb_preview(&s.read(cx).options(cx));
        content
          .child(
            field(muted)
              .child(label("CSV 路径", muted))
              .child(Input::new(&s.read(cx).path)),
          )
          .child(
            gpui_kit::component::h_flex()
              .gap_4()
              .w_full()
              .child(
                field(muted)
                  .flex_1()
                  .child(label("引号", muted))
                  .child(Input::new(&s.read(cx).quote)),
              )
              .child(
                field(muted)
                  .flex_1()
                  .child(label("表名", muted))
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
                  .child(label("每块行数", muted))
                  .child(Input::new(&s.read(cx).chunk_size)),
              )
              .child(
                Checkbox::new("all-varchar")
                  .label("全部按 VARCHAR 读入")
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
                this.child(div().text_xs().text_color(muted).child("导入中，请稍候…"))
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
              .label("取消")
              .on_click(|_, window, cx| window.close_dialog(cx)),
          )
          .child(
            Button::new("load-csv-ok")
              .small()
              .primary()
              .label(if running {
                "导入中…"
              } else {
                "开始导入"
              })
              .disabled(running)
              .on_click({
                let s = s.clone();
                let service = service_for_ok.clone();
                let done = done_for_ok.clone();
                move |_, window, cx| {
                  let options = s.read(cx).options(cx);
                  if let Err(err) = options.normalized_path() {
                    window.push_notification(Notification::error(err.to_string()), cx);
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
                      Err(err) => log::error!("CSV 导入失败: {err}"),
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

/// 「将写入 xxx.duckdb」的提示文案。空路径时给出占位说明。
fn duckdb_preview(options: &LoadCsvOptions) -> String {
  let path = options.path.trim();
  if path.is_empty() {
    return "目标库：与 CSV 同目录的同名 .duckdb".to_string();
  }
  let path = std::path::Path::new(path);
  format!("目标库：{}", options.duckdb_path(path).to_string_lossy())
}
