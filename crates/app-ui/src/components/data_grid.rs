//! Data grid (P1-5): `TableDelegate` + `DataTable`, replacing `CanvasTable.tsx`.
//!
//! The §5.5 capability map and the "drop transpose / pivot" decision live here:
//!
//! | Old capability | Now |
//! | --- | --- |
//! | Virtual scrolling (rows/columns) | built into `DataTable` |
//! | Pinned columns | delegate maps the pin sets to `Column::fixed_left/right` |
//! | Column resize / move | `col_resizable(true)` / `col_movable(true)` |
//! | Sorting | `Column::sortable()` + [`TableDelegate::perform_sort`] feeding `order_by` |
//! | Cell selection | `cell_selectable(true)` |
//! | Context menu | [`TableDelegate::context_menu`]: copy / copy as CSV |
//! | Row-number column | delegate-owned `#` column (Kit's `row_header` draws an empty strip) |
//! | Type formatting | [`crate::format`] (decimal padding, date template, float precision) |
//! | Greyed nulls | `render_td` colours by `is_null` |
//! | **Transpose / pivot** | **removed**, not implemented, no entry point |

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::{
  App, Context, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, TextStyle,
  Window, WindowTextSystem, div, px,
};

use app_service::Text;
use app_service::i18n::Locale;

use crate::format::{FormatConfig, format_cell, is_numeric};
use crate::table_data::{OrderBy, TableData};
use crate::tree_data::{DbNode, DbTree};

/// Rows sampled when measuring a column width.
///
/// Shaping all 500 rows of a page is waste: width is decided by the longest values, and 64
/// rows cover timestamps, amounts and identifiers - well under one screen of rows.
const WIDTH_SAMPLE_ROWS: usize = 64;

/// Cells longer than this are pinned at the cap instead of being shaped (log / JSON columns).
const WIDTH_SAMPLE_CHARS: usize = 96;

/// Sum of the cell's left and right padding (`Size::Medium` = 8 + 8).
const CELL_PADDING: f32 = 16.;

/// Fixed room for the header sort arrows.
const SORT_ICON: f32 = 18.;

/// Extra horizontal space on top of the text width.
const CELL_CHROME: Pixels = px(CELL_PADDING + SORT_ICON);

const MIN_COLUMN_WIDTH: Pixels = px(96.);

/// Index of the synthetic row-number column.
///
/// Kit's `row_header(true)` reserves a 12 px strip for row selection but renders no content and
/// exposes no hook to draw into it, so the number column is a real column owned by this delegate:
/// column 0 is the index, columns `1..` map to the data batch at `col_ix - 1`.
const INDEX_COL: usize = 0;

/// Character advance used to size the index gutter (Consolas 14 px is ~8.4).
const INDEX_COLUMN_CHAR: f32 = 9.;

/// Floor for the index gutter, so two-digit pages do not look cramped.
const INDEX_COLUMN_MIN: f32 = 48.;

/// Column width cap. The old vtable measured content and capped it at 200 as well; this
/// keeps the same magnitude: wider values belong in SQL truncation or an export, not in a
/// table stretched into a single line.
const MAX_COLUMN_WIDTH: Pixels = px(320.);

/// Cell font size. The grid uses `Size::Medium`'s `text_sm` (0.875 × 16rem).
/// Changing the table `Size` requires updating this too, or every measured width drifts.
const CELL_FONT_SIZE: Pixels = px(14.);

/// Interaction requests emitted by the grid and handled by the outer view.
///
/// Why not `cx.emit`: `TableState<D>` only implements `EventEmitter<TableEvent>`, so the
/// delegate cannot push custom events into it. A "sink closure" forwards requests to whoever
/// owns the `Entity<TableView>`, erasing the entity type so `components` needs to know
/// nothing about `views`.
#[derive(Debug, Clone, PartialEq)]
pub enum GridRequest {
  /// A new sort has to be applied by re-querying.
  SortChanged(Option<OrderBy>),
  /// Copy the selected cells to the clipboard.
  CopySelection {
    rows: Vec<usize>,
    cols: Vec<usize>,
    as_csv: bool,
  },
}

/// The grid delegate.
pub struct DataGridDelegate {
  data: Arc<TableData>,
  format: FormatConfig,
  order_by: Option<OrderBy>,
  /// Pinned column names (the old `leftPinnedCols` / `rightPinnedCols`).
  left_pinned: HashSet<String>,
  right_pinned: HashSet<String>,
  /// Selection (row, column) mirrored from `TableState`, used by the context menu.
  selection: Option<(usize, usize)>,
  /// Row number of the first row on this page (page index × page size).
  ///
  /// The batch only knows its own rows; without the offset every page would restart at 1.
  row_offset: usize,
  /// Content-measured column widths, indexed by column.
  ///
  /// `column()` only has `&self`, hence `RefCell`: cleared on every data change, measured once
  /// per column. Skipping this truncates the rightmost values - type-guessed widths are always
  /// dozens of pixels short for values like `2004-01-23 06:39:30 +08:00`.
  widths: RefCell<Vec<Option<Pixels>>>,
  /// Request outlet; when unset, interactions only mutate local state.
  sink: Option<GridSink>,
  /// Language for the empty-state line. Not read from a global: `TableView` keeps it in step
  /// with `AppState.locale` (design 0006 §5).
  locale: Locale,
}

/// Callback that pushes grid requests to the outer view.
///
/// An alias for two reasons: `clippy::type_complexity` rejects the inline
/// `Option<Rc<dyn Fn(GridRequest, &mut App)>>`, and this type-erasing outlet deserves a name
/// so readers do not have to parse the signature each time.
pub type GridSink = Rc<dyn Fn(GridRequest, &mut App)>;

impl DataGridDelegate {
  /// Keep the empty-state line in step with the window language.
  pub fn set_locale(&mut self, locale: Locale) {
    self.locale = locale;
  }

  pub fn new(
    data: Arc<TableData>,
    format: FormatConfig,
    order_by: Option<OrderBy>,
    locale: Locale,
  ) -> Self {
    Self {
      data,
      format,
      order_by,
      left_pinned: HashSet::new(),
      right_pinned: HashSet::new(),
      selection: None,
      row_offset: 0,
      widths: RefCell::new(Vec::new()),
      sink: None,
      locale,
    }
  }

  pub fn set_sink(&mut self, sink: GridSink) {
    self.sink = Some(sink);
  }

  /// Mirror the selection so the context menu knows what to copy.
  pub fn set_selection(&mut self, selection: Option<(usize, usize)>) {
    self.selection = selection;
  }

  /// First row number of the page currently in `data` (see `row_offset`).
  pub fn set_row_offset(&mut self, offset: usize) {
    self.row_offset = offset;
  }

  /// Displayed row number for a batch row: 1-based and continuous across pages.
  fn row_number(&self, row_ix: usize) -> usize {
    self.row_offset + row_ix + 1
  }

  /// Width of the index gutter: enough digits for the whole result, not for the page.
  fn index_width(&self) -> Pixels {
    let digits = self.data.total.max(1).to_string().len().max(2);
    let text = CELL_PADDING + digits as f32 * INDEX_COLUMN_CHAR;
    px(text.max(INDEX_COLUMN_MIN))
  }

  /// Data-batch column behind a delegate column, `None` for the index gutter.
  fn data_col(col_ix: usize) -> Option<usize> {
    col_ix.checked_sub(INDEX_COL + 1)
  }

  fn dispatch(&self, request: GridRequest, cx: &mut App) {
    if let Some(sink) = &self.sink {
      sink(request, cx);
    }
  }

  pub fn set_data(&mut self, data: Arc<TableData>, format: FormatConfig) {
    self.data = data;
    self.format = format;
    // New data means widths must be measured again: the same column may hold very different values.
    self.widths.borrow_mut().clear();
  }

  pub fn set_order_by(&mut self, order_by: Option<OrderBy>) {
    self.order_by = order_by;
  }

  pub fn data(&self) -> &Arc<TableData> {
    &self.data
  }

  /// Column width measured from content, not guessed from the type.
  ///
  /// The old vtable measured content (capped at 200px); the port replaced that with a
  /// per-type constant, so `2004-01-23 06:39:30 +08:00` inside a `VARCHAR` lost its tail at
  /// 170px. This restores measurement: header plus the first [`WIDTH_SAMPLE_ROWS`] rows.
  fn column_width(&self, col_ix: usize, cx: &App) -> Pixels {
    if let Some(width) = self.widths.borrow().get(col_ix).copied().flatten() {
      return width;
    }

    let width = self.measure_column(col_ix, cx);
    let mut widths = self.widths.borrow_mut();
    if widths.len() <= col_ix {
      widths.resize(col_ix + 1, None);
    }
    widths[col_ix] = Some(width);
    width
  }

  fn measure_column(&self, col_ix: usize, cx: &App) -> Pixels {
    let text_system = WindowTextSystem::new(cx.text_system().clone());
    let mut widest = measure_text(
      self.data.column_name(col_ix).unwrap_or_default(),
      &text_system,
    );

    let Some(array) = self.data.column(col_ix) else {
      return widest + CELL_CHROME;
    };

    for row in 0..self.data.row_count().min(WIDTH_SAMPLE_ROWS) {
      let cell = format_cell(array, row, self.format);
      // Very long text (logs, JSON) is not measured: it always hits the cap, so shaping it is pointless.
      if cell.text.len() > WIDTH_SAMPLE_CHARS {
        widest = MAX_COLUMN_WIDTH;
        break;
      }
      widest = widest.max(measure_text(&cell.text, &text_system));
      if widest >= MAX_COLUMN_WIDTH {
        widest = MAX_COLUMN_WIDTH;
        break;
      }
    }

    (widest + CELL_CHROME).clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH)
  }

  /// Pin a column to a side. A column can only be pinned on one side.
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
    self.data.column_count() + 1
  }

  fn rows_count(&self, _: &App) -> usize {
    self.data.row_count()
  }

  fn column(&self, col_ix: usize, cx: &App) -> Column {
    // The index gutter: pinned, fixed width, not sortable or draggable. `selectable(false)`
    // keeps cell selection and the copy menu off the row numbers.
    if col_ix == INDEX_COL {
      return Column::new("#", "#")
        .width(self.index_width())
        .text_right()
        .fixed_left()
        .resizable(false)
        .movable(false)
        .selectable(false);
    }

    let data_ix = Self::data_col(col_ix).unwrap_or_default();
    let Some(name) = self.data.column_name(data_ix) else {
      return Column::new("", "");
    };
    let dtype = self.data.column_type(data_ix);

    let mut column = Column::new(name.to_string(), name.to_string())
      .width(self.column_width(data_ix, cx))
      .resizable(true)
      .movable(true)
      .sortable();

    if dtype.is_some_and(is_numeric) {
      column = column.text_right();
    }

    // Pinned columns must keep visual order (left ones first, right ones last); after a
    // header reorder `Column::fixed` still applies per column.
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
    let Some(data_ix) = Self::data_col(col_ix) else {
      return;
    };
    let Some(name) = self.data.column_name(data_ix).map(str::to_string) else {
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
    // Sorting must run in the database: this page has only 500 rows, so sorting locally gives
    // a different order per page. The request goes to the outer view, which re-queries.
    self.dispatch(GridRequest::SortChanged(next), cx);
  }

  fn render_td(
    &mut self,
    row_ix: usize,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    // Quiet, tabular row number. Muted like the null marker so it never competes with data.
    if col_ix == INDEX_COL {
      let muted = cx.theme().muted_foreground;
      return div()
        .text_color(muted)
        .child(SharedString::from(self.row_number(row_ix).to_string()))
        .into_any_element();
    }

    let Some(data_ix) = Self::data_col(col_ix) else {
      return div().into_any_element();
    };
    let Some(array) = self.data.column(data_ix) else {
      return div().into_any_element();
    };

    let cell = format_cell(array, row_ix, self.format);

    if cell.is_null {
      // The old version rendered nulls as a grey `<null>`, distinct from the string "null".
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
    let Some(data_col) = Self::data_col(col) else {
      // The index gutter has nothing to copy, pin or name.
      return menu;
    };
    let column = self
      .data
      .column_name(data_col)
      .unwrap_or_default()
      .to_string();

    // The old header menu had four items: copy field name, pin left, pin right, clear pins.
    // Header right-clicks go through the same `context_menu` in Kit (row 0 is a data row too),
    // so the two groups are split by whether the selection is the header.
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
                cols: vec![data_col],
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
                cols: vec![data_col],
                as_csv: true,
              },
              cx,
            );
          });
        }
      }))
  }

  fn cell_text(&self, row_ix: usize, col_ix: usize, _cx: &App) -> String {
    if col_ix == INDEX_COL {
      return self.row_number(row_ix).to_string();
    }
    Self::data_col(col_ix)
      .and_then(|data_ix| self.data.column(data_ix))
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
      .child(self.locale.text(Text::NoData))
  }
}

/// The data view opened by clicking a table node in the tree.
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

/// Width of one line of text, shaped with the real font.
///
/// Not "char count × average width": CJK, emoji and proportional fonts all make that estimate
/// too small, and too small *is* the truncated-right-edge bug. `layout_line` caches per text
/// internally, so repeating it within a page is cheap.
fn measure_text(text: &str, text_system: &WindowTextSystem) -> Pixels {
  if text.is_empty() {
    return px(0.);
  }
  let run = TextStyle::default().to_run(text.len());
  text_system
    .layout_line(
      SharedString::from(text.to_string()),
      CELL_FONT_SIZE,
      &[run],
      None,
    )
    .width
}
