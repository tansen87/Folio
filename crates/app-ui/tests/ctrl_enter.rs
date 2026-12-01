//! `Ctrl-Enter` 的真实派发路径（P2 回归测试）。
//!
//! `gpui-base` 在 `Input` 上下文里把 `ctrl-enter`（macOS 为 `cmd-enter`）
//! 绑定成 `Enter { secondary: true }`；`app-ui::init` 又把同一个键绑成
//! `RunQuery`。两条绑定的 action 不同，谁生效取决于**上下文深度**：
//!
//! - `RunQuery` 没有上下文谓词 → `binding_enabled` 返回 `contexts.len()`（最深）；
//! - `Enter` 带 `Some("Input")` 谓词 → 深度是 `Input` 在上下文栈里的位置。
//!
//! `keymap` 把全部匹配项按深度**降序**返回（`keymap.rs` 的
//! `resolve_bindings_for_input`），`window.rs` 随后逐条派发，任一绑定消费
//! 按键就停。所以 `RunQuery` 先执行，编辑器连 `PressEnter` 都发不出来。
//!
//! 这条测试把这个顺序钉住：如果将来有人把执行动作从根元素移到别处，或
//! 认为「更具体的 `Input` 绑定会覆盖」，测试会立刻失败。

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

/// 观测计数。放在 `Rc<Cell<_>>` 里，让订阅回调和动作回调写同一处。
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
      // 与 `QueryView` 完全相同的接线：动作挂在根元素上。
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

  // 让编辑器拿到焦点，上下文栈里出现 `Input`，这才是最容易被误判的场景。
  //
  // 全部放进同一个 `VisualTestContext::update`：外面只有
  // `&mut VisualTestContext`，拿不到 `&App`；`read` / `update` 的可变借用
  // 又互斥，分成多次调用会撞借用。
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
    "RunQuery 必须被派发一次：它没有上下文谓词，深度最深，先于 Input 的 Enter 生效"
  );
  assert_eq!(
    counts.secondary_enter.get(),
    0,
    "RunQuery 消费了按键，编辑器不应再收到 secondary PressEnter —— \
     若这里变成 1，说明执行动作不再是 Ctrl-Enter 的第一落点，会与编辑器换行/提交语义冲突"
  );
}
