//! The real `Ctrl-Enter` dispatch path (P2 regression test).
//!
//! `gpui-base` binds `ctrl-enter` (`cmd-enter` on macOS) inside `Input` to
//! `Enter { secondary: true }`, while `app-ui::init` binds the same key to `RunQuery`. The two
//! bindings carry different actions, so **context depth** decides which one runs:
//!
//! - `RunQuery` has no predicate -> `binding_enabled` returns `contexts.len()` (deepest);
//! - `Enter` has `Some("Input")` -> its depth is `Input`'s position in the context stack.
//!
//! `keymap` returns all matches in **descending** depth order (`resolve_bindings_for_input` in
//! `keymap.rs`), and `window.rs` dispatches them until one consumes the key. `RunQuery` runs
//! first, so the editor never even emits `PressEnter`.
//!
//! This pins that order: moving the run action off the root, or trusting "the more specific
//! `Input` binding wins", fails this test immediately.

use std::cell::Cell;
use std::rc::Rc;

use app_service::sql_completion::SqlCompletion;
use app_ui::RunQuery;
use app_ui::components::sql_editor::{MetaSource, SqlEditor};
use gpui_kit::component::input::InputEvent;
use gpui_kit::{
  App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyBinding,
  ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
};

/// Observation counters. Shared by the subscription and the action callback via `Rc<Cell<_>>`.
#[derive(Clone, Default)]
struct Counts {
  secondary_enter: Rc<Cell<usize>>,
  run_query: Rc<Cell<usize>>,
}

struct Harness {
  editor: Entity<SqlEditor>,
  counts: Counts,
}

impl Render for Harness {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    div()
      .id("probe-root")
      .size_full()
      // Same wiring as `QueryView`: the action is attached to the root element.
      .on_action(cx.listener(|this: &mut Self, _: &RunQuery, _, _| {
        let cell = this.counts.run_query.clone();
        cell.set(cell.get() + 1);
      }))
      .child(self.editor.clone())
  }
}

#[gpui_kit::test]
fn ctrl_enter_dispatches_run_query_before_the_editors_enter(cx: &mut TestAppContext) {
  cx.update(app_ui::init);
  cx.update(|cx| cx.bind_keys([KeyBinding::new("ctrl-enter", RunQuery, None)]));

  let counts = Counts::default();
  let counts_for_view = counts.clone();

  let (view, cx) = cx.add_window_view(move |window, cx| {
    let meta: MetaSource = Rc::new(|_: &App| SqlCompletion::default());
    let editor = cx.new(|cx| SqlEditor::new(window, cx, "select 1", meta, |_, _| {}));

    let state = editor.read(cx).state().clone();
    let counter = counts_for_view.secondary_enter.clone();
    cx.subscribe_in(&state, window, move |_, _, event: &InputEvent, _, _| {
      if matches!(
        event,
        InputEvent::PressEnter {
          secondary: true,
          ..
        }
      ) {
        counter.set(counter.get() + 1);
      }
    })
    .detach();

    Harness {
      editor,
      counts: counts_for_view.clone(),
    }
  });

  // Focus the editor so `Input` appears in the context stack - the case most likely to be
  // misjudged.
  //
  // Everything goes into one `VisualTestContext::update`: outside it there is only
  // `&mut VisualTestContext` and no `&App`, while `read` / `update` borrows are mutually
  // exclusive, so separate calls would collide.
  VisualTestContext::update(cx, |window, cx| {
    let editor = view.read(cx).editor.clone();
    let state = editor.read(cx).state().clone();
    state.update(cx, |input, cx| input.focus(window, cx));
    window.draw(cx).clear(cx);
  });

  cx.simulate_keystrokes("ctrl-enter");

  assert_eq!(
    counts.run_query.get(),
    1,
    "RunQuery 必须被派发一次: 它没有上下文谓词, 深度最深, 先于 Input 的 Enter 生效"
  );
  assert_eq!(
    counts.secondary_enter.get(),
    0,
    "RunQuery 消费了按键, 编辑器不应再收到 secondary PressEnter -- \
     若这里变成 1, 说明执行动作不再是 Ctrl-Enter 的第一落点, 会与编辑器换行/提交语义冲突"
  );
}
