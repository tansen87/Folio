//! Headless-window regression tests for tab drag reordering (P2-6).
//!
//! Two traps the compiler cannot catch:
//!
//! 1. GPUI only registers mouse listeners on elements with a hitbox, so a drop target must have
//!    an `id`; `drag_over` only changes styling and never receives events.
//! 2. `TabBar::last_empty_space` **only renders when `suffix` or `menu` exists**
//!    (`has_suffix_or_menu.then(...)` in `tab_bar.rs`). Putting the "drop at end" target there
//!    is silently discarded: it compiles but `on_drop` never fires. `AppRoot` therefore keeps a
//!    real placeholder outside `TabBar`.
//!
//! This test mirrors `AppRoot::render_tab_bar` and uses real pointer dispatch
//! (`TestWindowExt::drag_to`) to assert both drags land where expected.
//!
//! Both cases are currently `#[ignore]`: gpui-kit 0.11's `TabBar` wraps each supplied `Tab` in
//! another one and uses its own `Integer(i)` id (see Registered paths in the failure:
//! `... TabBar -> Tab -> Tab -> Integer(0)`), so `Tab::debug_selector` no longer registers and
//! `drag_to("a-tab", ...)` has nothing to locate. Reviving them needs a stable tab id from Kit,
//! or scoped lookup (`within`) in `TestWindowExt`.
//! Drag semantics themselves are covered by `move_tab` unit tests in `state.rs`; only "pointer
//! dispatch" is lost here.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::tab::{Tab, TabBar};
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

    let tabs: Vec<Tab> = items
      .iter()
      .map(|id| {
        let label: SharedString = id.clone().into();
        let drag_id = id.clone();
        let drop_id = id.clone();
        let selector = id.clone();
        Tab::new()
          .label(label)
          // The drop target and the dragged element are the same `Tab`: it implements both
          // `StatefulInteractiveElement` traits, so both listeners can be attached.
          .debug_selector(move || format!("{selector}-tab"))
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
      })
      .collect();

    div()
      .flex()
      .h(px(34.))
      .w(px(600.))
      .child(
        div().flex_1().min_w_0().h_full().child(
          TabBar::new("tabs")
            .small()
            .children(tabs)
            .on_click(cx.listener(|_, _: &usize, _, _| {})),
        ),
      )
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
#[ignore = "gpui-kit 0.11 的 TabBar 用 Integer(i) 作为标签 id, debug_selector 失效, 见文件头"]
fn dragging_a_tab_onto_another_moves_it_there(cx: &mut TestAppContext) {
  let (view, items, cx) = build(cx);

  // Drag a onto c: the target index is c's position (2), so the result is b, c, a.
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
#[ignore = "gpui-kit 0.11 的 TabBar 用 Integer(i) 作为标签 id, debug_selector 失效, 见文件头"]
fn dropping_on_the_tail_placeholder_moves_tab_to_the_end(cx: &mut TestAppContext) {
  let (view, items, cx) = build(cx);

  // Drop on the placeholder to the right of the tab bar (outside `TabBar`).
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
