//! 标签拖拽重排（P2-6）的无头窗口回归测试。
//!
//! 两个编译期看不出来的坑：
//!
//! 1. GPUI 只在元素有 hitbox 时才注册鼠标监听，所以落点必须有 `id`；
//!    `drag_over` 只影响样式，不负责接收。
//! 2. `TabBar::last_empty_space` **只在 `suffix` 或 `menu` 存在时才渲染**
//!    （`tab_bar.rs` 的 `has_suffix_or_menu.then(...)`）。把「拖到末尾」的
//!    落点放进去会被静默丢弃：编译通过、运行时永远收不到 `on_drop`。
//!    `AppRoot` 因此在 `TabBar` 外侧留了一个真实占位块。
//!
//! 这条测试复刻 `AppRoot::render_tab_bar` 的结构，用真实指针派发（
//! `TestWindowExt::drag_to`）断言两种拖动都落到预期位置。
//!
//! **目前是 `#[ignore]`**：`gpui-kit` 0.11 的 `TabBar` 会把传入的 `Tab` 再包一层
//! 并用自己的 `Integer(i)` 作为元素 id（见失败信息里的 Registered paths：
//! `… TabBar → Tab → Tab → Integer(0)`），`Tab::debug_selector` 因此不再注册，
//! `drag_to("a-tab", …)` 无从定位。要复活这两条用例，需要等 Kit 暴露稳定的
//! 标签 id，或让 `TestWindowExt` 支持按作用域查找（`within`）后再改写。
//! 拖拽语义本身由 `state.rs` 的 `move_tab` 单测覆盖，这里丢的只是「指针派发」。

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

/// 拖拽载荷：与 `AppRoot::TabDrag` 同构（这里只带 id）。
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

/// 被拖拽的标签栏。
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
          // 落点与被拖元素是同一个 `Tab`：它同时实现了
          // `StatefulInteractiveElement`，两种监听都能挂。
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
#[ignore = "gpui-kit 0.11 的 TabBar 用 Integer(i) 作为标签 id，debug_selector 失效，见文件头"]
fn dragging_a_tab_onto_another_moves_it_there(cx: &mut TestAppContext) {
  let (view, items, cx) = build(cx);

  // 把 a 拖到 c 上：目标下标是 c 的位置（2），结果应为 b, c, a。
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
#[ignore = "gpui-kit 0.11 的 TabBar 用 Integer(i) 作为标签 id，debug_selector 失效，见文件头"]
fn dropping_on_the_tail_placeholder_moves_tab_to_the_end(cx: &mut TestAppContext) {
  let (view, items, cx) = build(cx);

  // 拖到标签栏右侧的占位块（`TabBar` 之外的落点）。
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
