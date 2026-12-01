//! P0-3 验证：中文输入法（IME）可用性。
//!
//! 这是整个迁移的**一票否决项**。SQL 编辑器与全局搜索都是必经路径，
//! 若输入法不可用且无 workaround，迁移必须暂停。
//!
//! 需要人工操作：在输入框中用中文输入法输入任意中文，观察候选词框位置
//! 与上屏结果，然后点击「记录结果」按钮把输入内容写入日志。

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

pub struct ImeProbe {
  /// 单行输入：验证普通文本框的中文输入。
  single: Entity<InputState>,
  /// 多行输入：验证 SQL 编辑器所处的多行场景。
  multi: Entity<TextareaState>,
  single_events: Vec<String>,
  multi_events: Vec<String>,
  last_committed: String,
}

impl ImeProbe {
  pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let single = cx.new(|cx| {
      InputState::new(window, cx).placeholder("单行：用中文输入法输入，例如 数据库查询")
    });

    let multi = cx.new(|cx| {
      TextareaState::new(window, cx).placeholder("多行：粘贴或输入一段 SQL，可含中文注释")
    });

    cx.subscribe(&single, |this: &mut Self, _, event: &InputEvent, _| {
      if let InputEvent::Change = event {
        this.single_events.push("change".into());
      }
    })
    .detach();

    cx.subscribe(&multi, |this: &mut Self, _, event: &InputEvent, _| {
      if let InputEvent::Change = event {
        this.multi_events.push("change".into());
      }
    })
    .detach();

    Self {
      single,
      multi,
      single_events: Vec::new(),
      multi_events: Vec::new(),
      last_committed: String::new(),
    }
  }
}

impl Render for ImeProbe {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;

    v_flex()
      .size_full()
      .gap_3()
      .p_6()
      .child(div().text_lg().child("P0-3 · 中文输入法验证"))
      .child(
        div()
          .text_sm()
          .text_color(muted)
          .child("1) 用中文输入法在下面两个框里各打一句中文  2) 确认候选框跟着光标  3) 点「记录结果」，日志会输出提交内容"),
      )
      .child(
        v_flex()
          .gap_2()
          .child(div().text_xs().text_color(muted).child("单行 InputState"))
          .child(Input::new(&self.single)),
      )
      .child(
        v_flex()
          .gap_2()
          .child(div().text_xs().text_color(muted).child("多行 TextareaState（对应 SQL 编辑器的场景）"))
          .child(Textarea::new(&self.multi).h(px(120.))),
      )
      .child(
        h_flex()
          .gap_2()
          .child(Button::new("record").primary().label("记录结果").on_click(
            cx.listener(|this, _, _window, cx| {
              let single = this.single.read(cx).value().to_string();
              let multi = this.multi.read(cx).value().to_string();
              this.last_committed = format!("{single}|{multi}");
              log::info!("P0-3 SINGLE({}) {:?}", single.chars().count(), single);
              log::info!("P0-3 MULTI({}) {:?}", multi.chars().count(), multi);
              log::info!(
                "P0-3 EVENTS single_changes={} multi_changes={}",
                this.single_events.len(),
                this.multi_events.len()
              );
              cx.notify();
            }),
          ))
          .child(Button::new("clear").label("清空").on_click(cx.listener(
            |this, _, window, cx| {
              this.single_events.clear();
              this.multi_events.clear();
              this.last_committed.clear();
              this.single.update(cx, |s, cx| s.set_value("", window, cx));
              this.multi.update(cx, |s, cx| s.set_value("", window, cx));
              cx.notify();
            },
          ))),
      )
      .child(div().text_sm().child(format!(
        "最近提交长度：{} 字符",
        self.last_committed.chars().count()
      )))
      .child(div().text_xs().text_color(muted).child(format!(
        "change 事件：single={} multi={}",
        self.single_events.len(),
        self.multi_events.len()
      )))
  }
}
