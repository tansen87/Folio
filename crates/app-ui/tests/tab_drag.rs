//! Headless-window regression tests for tab drag reordering (P2-6).
//!
//! Two traps the compiler cannot catch:
//!
//! 1. GPUI only registers mouse listeners on elements with a hitbox, so a drop target must have
//!    an `id`; `drag_over` only changes styling and never receives events.
//! 2. A drop target placed inside a component that skips its "empty tail" slot is silently
//!    discarded: it compiles but `on_drop` never fires. `AppRoot` therefore keeps a real
//!    placeholder beside the strip.
//!
//! Both cases are `#[ignore]`d, and the reason survived the redesign: `drag_to` resolves targets
//! through `gpui_base::test_support`'s element registry, which only Kit's own widgets populate.
//! The strip is hand-drawn since design 0004 (plain `div`s with ids), so `registered_paths` stays
//! empty and there is nothing to locate. `move_tab` in `state.rs` covers the reorder semantics;
//! what is missing here is only the pointer-dispatch half.
//!
//! This test mirrors `AppRoot::render_tab_bar` and uses real pointer dispatch
//! (`TestWindowExt::drag_to`) to assert both drags land where expected.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
  AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
  Render, SharedString, StatefulInteractiveElement as _, Styled as _, TestAppContext,
  VisualTestContext, Window, div, px,
};

/// Drag payload: mirrors `AppRoot::TabDrag` but carries only the id.
#[derive(Clone)]
struct Drag {
  id: String,
}

struct Preview {
  label: SharedString,
}

impl Render for Preview {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().px_2().child(self.label.clone())
  }
}

/// The tab bar under test.
struct Bar {
  items: Rc<RefCell<Vec<String>>>,
}

impl Bar {
  fn order(&self) -> Vec<String> {
    self.items.borrow().clone()
  }

  fn move_to(&mut self, id: &str, to: usize) {
    let mut items = self.items.borrow_mut();
    let Some(from) = items.iter().position(|item| item == id) else {
      return;
    };
    let to = to.min(items.len().saturating_sub(1));
    if from == to {
      return;
    }
    let item = items.remove(from);
    items.insert(to, item);
  }
}

impl Render for Bar {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let items = self.order();

    let tabs = items.iter().map(|id| {
      let label: SharedString = id.clone().into();
      let drag_id = id.clone();
      let drop_id = id.clone();
      let selector = id.clone();
      div()
        .id(SharedString::from(format!("{selector}-tab")))
        .debug_selector(move || format!("{selector}-tab"))
        .flex()
        .items_center()
        .h(px(30.))
        .px_2()
        .child(label)
        // The drop target and the dragged element are the same node: a stateful `div`
        // implements both listeners.
        .on_drag(Drag { id: drag_id }, |drag: &Drag, _, _, cx| {
          cx.new(|_| Preview {
            label: drag.id.clone().into(),
          })
        })
        .drag_over::<Drag>(|style, _, _, _| style)
        .on_drop(cx.listener(move |this, drag: &Drag, _, cx| {
          let target = this
            .order()
            .iter()
            .position(|item| item == &drop_id)
            .unwrap_or(0);
          this.move_to(&drag.id, target);
          cx.notify();
        }))
    });

    div()
      .flex()
      .h(px(36.))
      .w(px(600.))
      .child(div().flex_1().min_w_0().h_full().flex().children(tabs))
      .child(
        div()
          .id("tail")
          .debug_selector(|| "tail".to_string())
          .flex_1()
          .min_w(px(24.))
          .h_full()
          .on_drop(cx.listener(|this, drag: &Drag, _, cx| {
            let last = this.order().len().saturating_sub(1);
            this.move_to(&drag.id, last);
            cx.notify();
          })),
      )
  }
}

fn build(
  cx: &mut TestAppContext,
) -> (
  Entity<Bar>,
  Rc<RefCell<Vec<String>>>,
  &mut VisualTestContext,
) {
  cx.update(app_ui::init);
  let items = Rc::new(RefCell::new(vec![
    "a".to_string(),
    "b".to_string(),
    "c".to_string(),
  ]));
  let for_view = items.clone();
  let (view, cx) = cx.add_window_view(move |_, _| Bar {
    items: for_view.clone(),
  });
  (view, items, cx)
}

#[gpui_kit::test]
#[ignore = "drag_to 的目标解析依赖 test_support 的元素注册表, 自绘 div 不在其中, 见文件头"]
fn dragging_a_tab_onto_another_moves_it_there(cx: &mut TestAppContext) {
  let (view, items, cx) = build(cx);

  // Drag a onto c: the target index is c's position (2), so the result is b, c, a.
  cx.update(|window, cx| {
    window.draw(cx).clear(cx);
  });
  VisualTestContext::update(cx, |window, cx| {
    window.drag_to("a-tab", "c-tab", cx);
  });

  assert_eq!(
    *items.borrow(),
    vec!["b".to_string(), "c".to_string(), "a".to_string()],
    "拖到某个标签上应把源标签插到它的位置"
  );
  let _ = view;
}

#[gpui_kit::test]
#[ignore = "drag_to 的目标解析依赖 test_support 的元素注册表, 自绘 div 不在其中, 见文件头"]
fn dropping_on_the_tail_placeholder_moves_tab_to_the_end(cx: &mut TestAppContext) {
  let (view, items, cx) = build(cx);

  // Drop on the placeholder to the right of the tab bar (outside the strip).
  cx.update(|window, cx| {
    window.draw(cx).clear(cx);
  });
  VisualTestContext::update(cx, |window, cx| {
    window.drag_to("a-tab", "tail", cx);
  });

  assert_eq!(
    *items.borrow(),
    vec!["b".to_string(), "c".to_string(), "a".to_string()],
    "拖到末尾占位块应把标签移到最后一个位置"
  );
  let _ = view;
}
