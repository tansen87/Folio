//! 数据表格（P1-5）：`TableDelegate` + `DataTable`，替代 `CanvasTable.tsx`。
//!
//! §5.5 的能力对照与「删除转置/交叉表」决定都落在这里：
//!
//! | 旧能力 | 现在 |
//! | --- | --- |
//! | 虚拟滚动（行/列） | `DataTable` 内建 |
//! | 固定列 | 委托里按 pin 集合给 `Column::fixed_left/right` |
//! | 列宽拖拽 / 列移动 | `col_resizable(true)` / `col_movable(true)` |
//! | 排序 | `Column::sortable()` + [`TableDelegate::perform_sort`] 接回 `order_by` |
//! | 单元格选择 | `cell_selectable(true)` |
//! | 右键菜单 | [`TableDelegate::context_menu`]：复制 / 复制为 CSV |
//! | 行号列 | `row_header(true)` |
//! | 类型格式化 | [`crate::format`]（Decimal 补零、日期模板、浮点精度） |
//! | 空值灰显 | `render_td` 里按 `is_null` 上色 |
//! | **转置 / 交叉表** | **删除**，不实现、不留入口 |

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::{App, Context, IntoElement, ParentElement as _, Styled as _, Window, div, px};

use crate::format::{FormatConfig, format_cell, is_numeric};
use crate::table_data::{OrderBy, TableData};
use crate::tree_data::{DbNode, DbTree};

/// 表格发出的交互请求，由外层视图接收后触发重新查询 / 复制。
///
/// 为什么不是 `cx.emit`：`TableState<D>` 只实现了 `EventEmitter<TableEvent>`，
/// 委托无法往里塞自定义事件。因此这里用一个「sink 闭包」把请求推给持有
/// `Entity<TableView>` 的那一层，实体类型在闭包里擦除，`components` 模块
/// 因此不需要知道 `views` 的任何类型。
#[derive(Debug, Clone, PartialEq)]
pub enum GridRequest {
  /// 需要按新的排序重新查询。
  SortChanged(Option<OrderBy>),
  /// 把选中的单元格复制到剪贴板。
  CopySelection {
    rows: Vec<usize>,
    cols: Vec<usize>,
    as_csv: bool,
  },
  /// 双击单元格：通知外层打开值查看器。
  OpenCell { row: usize, col: usize },
}

/// 表格委托。
pub struct DataGridDelegate {
  data: Arc<TableData>,
  format: FormatConfig,
  order_by: Option<OrderBy>,
  /// 左/右固定列的列名集合（旧版 `leftPinnedCols` / `rightPinnedCols`）。
  left_pinned: HashSet<String>,
  right_pinned: HashSet<String>,
  /// 选区（行号, 列号），从 `TableState` 同步过来，供右键菜单使用。
  selection: Option<(usize, usize)>,
  /// 请求出口；未设置时交互只改自身状态，不做任何外部动作。
  sink: Option<GridSink>,
}

/// 表格把交互请求推给外层视图的回调。
///
/// 抽成别名有两个原因：`clippy::type_complexity` 会拒绝内联的
/// `Option<Rc<dyn Fn(GridRequest, &mut App)>>`；更重要的是给这个
/// 「实体类型擦除」的出口一个名字，读代码时不用每次解析签名。
pub type GridSink = Rc<dyn Fn(GridRequest, &mut App)>;

impl DataGridDelegate {
  pub fn new(data: Arc<TableData>, format: FormatConfig, order_by: Option<OrderBy>) -> Self {
    Self {
      data,
      format,
      order_by,
      left_pinned: HashSet::new(),
      right_pinned: HashSet::new(),
      selection: None,
      sink: None,
    }
  }

  pub fn set_sink(&mut self, sink: GridSink) {
    self.sink = Some(sink);
  }

  /// 同步选区，供右键菜单判断「复制什么」。
  pub fn set_selection(&mut self, selection: Option<(usize, usize)>) {
    self.selection = selection;
  }

  fn dispatch(&self, request: GridRequest, cx: &mut App) {
    if let Some(sink) = &self.sink {
      sink(request, cx);
    }
  }

  pub fn set_data(&mut self, data: Arc<TableData>, format: FormatConfig) {
    self.data = data;
    self.format = format;
  }

  pub fn set_order_by(&mut self, order_by: Option<OrderBy>) {
    self.order_by = order_by;
  }

  pub fn data(&self) -> &Arc<TableData> {
    &self.data
  }

  /// 切换某列的固定侧。同一列只允许固定在一侧。
  pub fn toggle_pin(&mut self, column: &str, side: PinSide) {
    match side {
      PinSide::Left => {
        self.right_pinned.remove(column);
        if !self.left_pinned.insert(column.to_string()) {
          self.left_pinned.remove(column);
        }
      }
      PinSide::Right => {
        self.left_pinned.remove(column);
        if !self.right_pinned.insert(column.to_string()) {
          self.right_pinned.remove(column);
        }
      }
      PinSide::Clear => {
        self.left_pinned.clear();
        self.right_pinned.clear();
      }
    }
  }

  pub fn pinned(&self) -> (usize, usize) {
    (self.left_pinned.len(), self.right_pinned.len())
  }

  fn sort_for(&self, column: &str, cx: &App) -> Option<ColumnSort> {
    let _ = cx;
    match &self.order_by {
      Some(order) if order.column == column => Some(if order.desc {
        ColumnSort::Descending
      } else {
        ColumnSort::Ascending
      }),
      _ => None,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinSide {
  Left,
  Right,
  Clear,
}

impl TableDelegate for DataGridDelegate {
  fn columns_count(&self, _: &App) -> usize {
    self.data.column_count()
  }

  fn rows_count(&self, _: &App) -> usize {
    self.data.row_count()
  }

  fn column(&self, col_ix: usize, cx: &App) -> Column {
    let Some(name) = self.data.column_name(col_ix) else {
      return Column::new("", "");
    };
    let dtype = self.data.column_type(col_ix);

    let mut column = Column::new(name.to_string(), name.to_string())
      .width(px(dtype.map(crate::format::default_width).unwrap_or(140.)))
      .resizable(true)
      .movable(true)
      .sortable();

    if dtype.is_some_and(is_numeric) {
      column = column.text_right();
    }

    // 固定列的摆放顺序必须与视觉顺序一致（左侧在前、右侧在后），
    // 表头重排后 `Column::fixed` 仍按列自身标记生效。
    if self.left_pinned.contains(name) {
      column = column.fixed_left();
    } else if self.right_pinned.contains(name) {
      column = column.fixed_right();
    }

    if let Some(sort) = self.sort_for(name, cx) {
      column.sort = Some(sort);
    }

    column
  }

  fn perform_sort(
    &mut self,
    col_ix: usize,
    sort: ColumnSort,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) {
    let Some(name) = self.data.column_name(col_ix).map(str::to_string) else {
      return;
    };

    let next = match sort {
      ColumnSort::Ascending => Some(OrderBy {
        column: name,
        desc: false,
      }),
      ColumnSort::Descending => Some(OrderBy {
        column: name,
        desc: true,
      }),
      ColumnSort::Default => None,
    };

    self.order_by = next.clone();
    // 排序要回数据库执行：本页只有 500 行，前端排序会得到「每页各自有序」
    // 这种错误结果。因此这里只把请求推给外层，由它触发重新查询。
    self.dispatch(GridRequest::SortChanged(next), cx);
  }

  fn render_td(
    &mut self,
    row_ix: usize,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    let Some(array) = self.data.column(col_ix) else {
      return div().into_any_element();
    };

    let cell = format_cell(array, row_ix, self.format);

    if cell.is_null {
      // 旧版把空值渲染成灰色 `<null>`，与真实字符串 "null" 区分开。
      let muted = cx.theme().muted_foreground;
      return div()
        .text_color(muted.opacity(0.7))
        .child(cell.text)
        .into_any_element();
    }

    div().child(cell.text).into_any_element()
  }

  fn context_menu(
    &mut self,
    _row_ix: usize,
    menu: PopupMenu,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> PopupMenu {
    let Some((row, col)) = self.selection else {
      return menu;
    };
    let column = self.data.column_name(col).unwrap_or_default().to_string();

    // 旧版的四个表头菜单项：复制列名、固定到左、固定到右、清除固定。
    // 列头右键在 Kit 里走同一个 `context_menu`（row 0 也是数据行），
    // 因此这里按「当前选中的是不是列头」拆成两组。
    let is_header = row == usize::MAX;
    if is_header {
      let grid = cx.entity();
      return menu
        .item(PopupMenuItem::new("Copy Field Name").on_click({
          let column = column.clone();
          move |_, _, cx: &mut App| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(column.clone()));
          }
        }))
        .separator()
        .item(PopupMenuItem::new("Pin to left").on_click({
          let grid = grid.clone();
          let column = column.clone();
          move |_, _, cx: &mut App| {
            grid.update(cx, |state, cx| {
              state.delegate_mut().toggle_pin(&column, PinSide::Left);
              cx.notify();
            });
          }
        }))
        .item(PopupMenuItem::new("Pin to right").on_click({
          let grid = grid.clone();
          let column = column.clone();
          move |_, _, cx: &mut App| {
            grid.update(cx, |state, cx| {
              state.delegate_mut().toggle_pin(&column, PinSide::Right);
              cx.notify();
            });
          }
        }))
        .item(PopupMenuItem::new("Clear pinned").on_click({
          let grid = grid.clone();
          move |_, _, cx: &mut App| {
            grid.update(cx, |state, cx| {
              state.delegate_mut().toggle_pin("", PinSide::Clear);
              cx.notify();
            });
          }
        }));
    }

    let grid = cx.entity();
    menu
      .item(PopupMenuItem::new("Copy").on_click({
        let grid = grid.clone();
        move |_, _, cx: &mut App| {
          grid.update(cx, |state, cx| {
            state.delegate().dispatch(
              GridRequest::CopySelection {
                rows: vec![row],
                cols: vec![col],
                as_csv: false,
              },
              cx,
            );
          });
        }
      }))
      .item(PopupMenuItem::new("Copy as CSV").on_click({
        let grid = grid.clone();
        move |_, _, cx: &mut App| {
          grid.update(cx, |state, cx| {
            state.delegate().dispatch(
              GridRequest::CopySelection {
                rows: vec![row],
                cols: vec![col],
                as_csv: true,
              },
              cx,
            );
          });
        }
      }))
  }

  fn cell_text(&self, row_ix: usize, col_ix: usize, _cx: &App) -> String {
    self
      .data
      .column(col_ix)
      .map(|array| crate::format::cell_copy_text(array, row_ix))
      .unwrap_or_default()
  }

  fn loading(&self, _: &App) -> bool {
    false
  }

  fn render_empty(
    &mut self,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    gpui_kit::component::h_flex()
      .size_full()
      .justify_center()
      .items_center()
      .gap_2()
      .text_color(muted)
      .child(Icon::new(IconName::Inbox).small())
      .child("没有数据")
  }
}

/// 树上的「表」节点点击后打开的数据视图。
pub fn openable_nodes(tree: &DbTree) -> Vec<&DbNode> {
  let mut out = Vec::new();
  for root in &tree.roots {
    collect_openable(root, &mut out);
  }
  out
}

fn collect_openable<'a>(node: &'a DbNode, out: &mut Vec<&'a DbNode>) {
  if node.kind.is_openable() {
    out.push(node);
  }
  for child in &node.children {
    collect_openable(child, out);
  }
}
