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
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, Context, Focusable as _, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
  MouseMoveEvent, ParentElement as _, Pixels, SharedString, Styled as _, TestSupportExt as _,
  TextStyle, Window, WindowTextSystem, div, px,
};

use app_service::Text;
use app_service::i18n::Locale;

use crate::format::{FormatConfig, format_cell, is_numeric, type_label};
use crate::table_data::{OrderBy, TableData};
use crate::theme;
use crate::tree_data::{DbNode, DbTree};

/// Rows sampled when measuring a column width.
///
/// Shaping all 500 rows of a page is waste: width is decided by the longest values, and 64
/// rows cover timestamps, amounts and identifiers - well under one screen of rows.
const WIDTH_SAMPLE_ROWS: usize = 64;

/// Cells longer than this are pinned at the cap instead of being shaped (log / JSON columns).
const WIDTH_SAMPLE_CHARS: usize = 96;

/// Cell padding around a cell's content: `Size::Medium`, i.e. `Size::table_cell_padding`.
///
/// The table hands `render_td` a box that is already inset by this much, so anything painted
/// with `inset_0` stops short of the cell's edges. The selection rectangle grows back out over
/// the padding ([`CELL_PAD_X`] / [`CELL_PAD_Y`]); without that, a block of selected cells is one
/// tinted tile per cell with the paper showing through the gutters, and its frame floats a few
/// pixels inside the table's own bounds instead of lining up with the header band.
const CELL_PAD_X: f32 = 8.;
const CELL_PAD_Y: f32 = 4.;

/// Sum of the cell's left and right padding.
const CELL_PADDING: f32 = CELL_PAD_X * 2.;

/// Fixed room for the header sort arrows.
const SORT_ICON: f32 = 18.;

/// Vertical gap between a header's column name and its type line.
const HEADER_LINE_GAP: f32 = 2.;

/// Type line size in the header: a step below the cell text (14), and the same 10.5 the tree
/// uses for a column's type, so the two read as one system.
const HEADER_TYPE_SIZE: Pixels = px(10.5);

/// Height of the header band, for `DataTable::header_row_height`.
///
/// The header stacks two lines (name over type). GPUI's default line height is the golden
/// ratio rounded, so 14 px takes 23 and 10.5 px takes 17: 23 + 2 + 17 = 42. The extra 4 px
/// keeps a single line of air above and below, and the band stays visibly a header rather than
/// a third row. Without this the cell would stay at the body row's 32 px and the type line
/// would be clipped, which is exactly the bug this replaced.
pub const HEADER_ROW_HEIGHT: Pixels = px(46.);

/// Extra horizontal space on top of the text width.
const CELL_CHROME: Pixels = px(CELL_PADDING + SORT_ICON);

const MIN_COLUMN_WIDTH: Pixels = px(96.);

/// Index of the synthetic row-number column.
///
/// Kit's `row_header(true)` reserves a 12 px strip for row selection but renders no content and
/// exposes no hook to draw into it, so the number column is a real column owned by this delegate:
/// column 0 is the index, columns `1..` map to the data batch at `col_ix - 1`.
const INDEX_COL: usize = 0;

/// Element id of the interactive wrapper around one cell.
///
/// The press / drag / release listeners need per-element state (`pending_mouse_down` and
/// friends), so every cell needs its own id. Two indices packed into one integer keeps that
/// free of per-frame allocations, which matters at ~400 visible cells.
fn cell_element_id(row_ix: usize, col_ix: usize) -> (&'static str, usize) {
  ("grid-cell", cell_index(row_ix, col_ix))
}

/// Row and column packed into one `usize`, for element ids that must be unique per cell.
fn cell_index(row_ix: usize, col_ix: usize) -> usize {
  (row_ix << 32) | (col_ix & 0xffff_ffff)
}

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
  /// Copy the selection (`cell` when the context menu asked for one specific cell).
  CopySelection {
    as_csv: bool,
    cell: Option<(usize, usize)>,
  },
}

/// A rectangle of grid cells, in **delegate** coordinates (column 0 is the `#` gutter).
///
/// One rectangle serves all four gestures: a dragged block, a whole row (full width), a whole
/// column (full height) and the whole page (both). Painting and copying read the same value -
/// there is no second, parallel idea of "what is selected".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSelection {
  /// Inclusive row range on the current page.
  pub rows: (usize, usize),
  /// Inclusive delegate-column range.
  pub cols: (usize, usize),
  /// Whether the header band is part of the block.
  ///
  /// Only the two gestures that select a *column* - a header click and the `#` corner - put it
  /// there, and it is a separate bit because `rows` cannot answer the question: a drag from the
  /// first row to the last covers every row without selecting the column, and a one-row result
  /// makes a single clicked cell look exactly like a whole selected column. Both gestures read
  /// this bit: the header paints itself as selected, and the clipboard leads with the column
  /// names (a pasted block without its field names is the bug this fixed).
  pub header: bool,
}

impl GridSelection {
  /// The rectangle between the press cell and the pointer, whichever way the drag went.
  pub fn between(anchor: (usize, usize), focus: (usize, usize)) -> Self {
    Self {
      rows: (anchor.0.min(focus.0), anchor.0.max(focus.0)),
      cols: (anchor.1.min(focus.1), anchor.1.max(focus.1)),
      header: false,
    }
  }

  pub fn contains(&self, row: usize, col: usize) -> bool {
    (self.rows.0..=self.rows.1).contains(&row) && (self.cols.0..=self.cols.1).contains(&col)
  }
}

/// Rows and **data** columns of `selection`, for the clipboard.
///
/// The `#` gutter is not data: keeping it would put a row counter in front of every copied
/// line and shift every column one to the right when pasted into a spreadsheet.
pub fn copy_rect(selection: GridSelection) -> (Vec<usize>, Vec<usize>) {
  let rows = (selection.rows.0..=selection.rows.1).collect();
  let cols = (selection.cols.0..=selection.cols.1)
    .filter_map(|col| col.checked_sub(INDEX_COL + 1))
    .collect();
  (rows, cols)
}

/// The grid delegate.
pub struct DataGridDelegate {
  data: Arc<TableData>,
  format: FormatConfig,
  order_by: Option<OrderBy>,
  /// Pinned column names (the old `leftPinnedCols` / `rightPinnedCols`).
  left_pinned: HashSet<String>,
  right_pinned: HashSet<String>,
  /// Selection rectangle; also the anchor a drag or Shift-click extends from.
  selection: Option<GridSelection>,
  /// Where the current gesture started, in delegate coordinates.
  ///
  /// Kept after the button comes up, so Shift-click extends from the previous block instead of
  /// starting a new one; a plain click replaces it.
  anchor: Option<(usize, usize)>,
  /// Whether a press is still held (a drag in progress). Separate from `anchor`: the anchor
  /// outlives the gesture, this does not.
  dragging: bool,
  /// Whether that gesture started on the header band.
  ///
  /// A band gesture stays a *column* gesture: dragging sideways widens the block across columns,
  /// and dragging down into the rows keeps the whole column selected instead of turning into a
  /// rectangle whose top edge is wherever the pointer happens to be (what a spreadsheet does too).
  header_drag: bool,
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
      anchor: None,
      dragging: false,
      header_drag: false,
      row_offset: 0,
      widths: RefCell::new(Vec::new()),
      sink: None,
      locale,
    }
  }

  pub fn set_sink(&mut self, sink: GridSink) {
    self.sink = Some(sink);
  }

  /// The current rectangle, or `None` before the first click.
  pub fn selection(&self) -> Option<GridSelection> {
    self.selection
  }

  /// Last row / column that can be selected on this page.
  fn last_row(&self) -> usize {
    self.data.row_count().saturating_sub(1)
  }

  fn last_col(&self) -> usize {
    self.data.column_count()
  }

  fn apply_selection(&mut self, selection: GridSelection, cx: &mut Context<TableState<Self>>) {
    if self.selection != Some(selection) {
      self.selection = Some(selection);
      cx.notify();
    }
  }

  /// Wash over one selected cell, painted **before** the cell's text.
  ///
  /// Two things differ from Kit's own selected-cell overlay: this one is the first child (so the
  /// value stays fully readable and the block can be tinted properly, while Kit's overlay sits on
  /// top of the text), and it grows back over the cell padding so it reaches the cell's edges.
  /// A block of cells therefore reads as one continuous field: the fills meet edge to edge, on the
  /// same lines as the header band and the table's own bounds.
  ///
  /// No border. The wash is the whole selection signal: a 1 px frame around every clicked cell
  /// and every dragged block added a second edge right next to the header band and the row rules,
  /// and it said nothing the fill did not already say.
  fn selection_overlay(
    &self,
    row_ix: usize,
    col_ix: usize,
    cx: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    div()
      // Identified so headless tests can compare the painted rectangle with the cell box.
      .id(("grid-selection", cell_index(row_ix, col_ix)))
      .test_support()
      .absolute()
      .top(px(-CELL_PAD_Y))
      .bottom(px(-CELL_PAD_Y))
      .left(px(-CELL_PAD_X))
      .right(px(-CELL_PAD_X))
      .bg(theme::selection_fill(cx))
  }

  /// Press on a cell: start a rectangle, or extend the previous one with Shift.
  ///
  /// The row-number gutter is special: pressing it selects whole rows and a vertical drag grows
  /// the range, which is the behaviour every data browser has.
  fn press(&mut self, row: usize, col: usize, shift: bool, cx: &mut Context<TableState<Self>>) {
    self.dragging = true;
    self.header_drag = false;
    if col == INDEX_COL {
      self.anchor = Some((row, INDEX_COL));
      let cols = (0, self.last_col());
      self.apply_selection(
        GridSelection {
          rows: (row, row),
          cols,
          header: false,
        },
        cx,
      );
      return;
    }

    let anchor = match (shift, self.anchor) {
      (true, Some(anchor)) if anchor.1 > INDEX_COL => anchor,
      _ => (row, col),
    };
    self.anchor = Some(anchor);
    self.apply_selection(GridSelection::between(anchor, (row, col)), cx);
  }

  /// Pointer moved over `(row, col)` with the button still down: grow the rectangle.
  fn drag_to(&mut self, row: usize, col: usize, cx: &mut Context<TableState<Self>>) {
    if !self.dragging {
      return;
    }
    if self.header_drag {
      self.drag_header(col, cx);
      return;
    }
    let Some(anchor) = self.anchor else {
      return;
    };
    if anchor.1 == INDEX_COL {
      let cols = (0, self.last_col());
      self.apply_selection(
        GridSelection {
          rows: (anchor.0.min(row), anchor.0.max(row)),
          cols,
          header: false,
        },
        cx,
      );
    } else {
      // Dragging left into the gutter must not select the row numbers as well.
      let col = col.max(INDEX_COL + 1);
      self.apply_selection(GridSelection::between(anchor, (row, col)), cx);
    }
  }

  fn release(&mut self) {
    self.dragging = false;
    self.header_drag = false;
  }

  /// Right click marks the cell it acts on.
  ///
  /// Outside the block it replaces the selection; inside it leaves the block alone, because the
  /// menu copies whatever is selected. Kit used to draw a faint outline on the right-clicked cell
  /// for this, but that outline comes from the cell overlay we switched off (see
  /// `theme::selection_fill`), and a menu that acts on a cell nobody highlighted is a guess.
  fn press_right(&mut self, row: usize, col: usize, cx: &mut Context<TableState<Self>>) {
    if self
      .selection
      .is_some_and(|selection| selection.contains(row, col))
    {
      return;
    }
    // Same shape as a left press, minus the drag: the right button never grows a rectangle.
    self.press(row, col, false, cx);
    self.dragging = false;
  }

  /// Press on a header: whole column(s), or the whole page on the `#` corner.
  ///
  /// The band is the multi-select surface for columns, the way the gutter is for rows: press and
  /// drag sideways to widen the block, Shift-press to extend from the previous selection. Column
  /// *reordering* is switched off (`TableView` builds the state with `col_movable(false)`)
  /// precisely because the band now belongs to selection - a drag there used to move the column,
  /// which cannot coexist with a drag that selects. That flag has no headless test: Kit's column
  /// drag runs on GPUI's drag-and-drop machinery, which `simulate_mouse_move` does not drive
  /// (the same reason `tests/tab_drag.rs` is ignored), so a sideways drag on the band has to be
  /// eyeballed once.
  ///
  /// This is one of the two gestures that put the header band inside the block
  /// (`GridSelection::header`).
  fn press_header(&mut self, col: usize, shift: bool, cx: &mut Context<TableState<Self>>) {
    let anchor = match (shift, self.anchor) {
      // Shift extends from wherever the last gesture started, whichever axis it was on: a cell
      // press followed by a Shift-press on a header grows the block up to the band.
      (true, Some(anchor)) => anchor.1,
      _ => col,
    };
    self.anchor = Some((0, anchor));
    self.dragging = true;
    self.header_drag = true;
    self.apply_selection(self.header_selection(anchor, col), cx);
  }

  /// Pointer moved along the band with the button down: widen the column block.
  fn drag_header(&mut self, col: usize, cx: &mut Context<TableState<Self>>) {
    if !(self.dragging && self.header_drag) {
      return;
    }
    let Some(anchor) = self.anchor else {
      return;
    };
    self.apply_selection(self.header_selection(anchor.1, col), cx);
  }

  /// The block for columns `anchor..=focus`, every row, header included.
  fn header_selection(&self, anchor: usize, focus: usize) -> GridSelection {
    let cols = if anchor == INDEX_COL {
      // The `#` corner already means "the whole page"; widening it cannot add anything.
      (0, self.last_col())
    } else {
      // Dragging back onto the corner stops at the first data column instead of jumping to the
      // whole page: the corner is not a wide column, it is a different gesture.
      let focus = focus.max(INDEX_COL + 1);
      (anchor.min(focus), anchor.max(focus))
    };
    GridSelection {
      rows: (0, self.last_row()),
      cols,
      header: true,
    }
  }

  /// First row number of the page currently in `data` (see `row_offset`).
  ///
  /// Rows are page-local, so paging drops the selection: keeping it would highlight the same
  /// screen positions while showing different data.
  pub fn set_row_offset(&mut self, offset: usize) {
    if self.row_offset != offset {
      self.selection = None;
      self.anchor = None;
      self.dragging = false;
      self.header_drag = false;
    }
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

  /// Type hint drawn after the column name, `None` for the index gutter and unknown schemas.
  ///
  /// Takes a *delegate* column index (the one `render_th` gets). `measure_column` works on a
  /// data index, so it builds the label itself from the batch's type there - passing a data
  /// index here would measure the neighbouring column's type (an off-by-one the width test
  /// caught).
  fn header_type(&self, col_ix: usize) -> Option<String> {
    let data_ix = Self::data_col(col_ix)?;
    self.data.column_type(data_ix).map(type_label)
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

  /// `col_ix` is a **data** column index here (the caller already skipped the index gutter).
  fn measure_column(&self, col_ix: usize, cx: &App) -> Pixels {
    let text_system = WindowTextSystem::new(cx.text_system().clone());
    // The header stacks the name over the type, so the cell has to be as wide as the wider of
    // the two lines (not the sum): otherwise `created_time`'s type line is clipped, and a
    // clipped line is the same bug as a truncated cell.
    let mut widest = measure_text(
      self.data.column_name(col_ix).unwrap_or_default(),
      &text_system,
    );
    if let Some(dtype) = self.data.column_type(col_ix) {
      widest = widest.max(measure_text_at(
        &type_label(dtype),
        HEADER_TYPE_SIZE,
        &text_system,
      ));
    }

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

  /// Header cell: the column name over its type (`created_time` / `TIMESTAMP`), the way
  /// DataGrip stacks them.
  ///
  /// A stack rather than one line: a type expression (`DECIMAL(18,2)`, `TIMESTAMPTZ`) next to
  /// a long name would either push the column far wider than its values need or force the type
  /// to be clipped. Two lines let the name keep the full width and the type stay legible.
  ///
  /// Kit draws the sort arrows as a sibling of this element and the cell's `text_align` (right
  /// for numeric columns) is inherited, so both lines follow the column's alignment.
  ///
  /// Clicking selects the whole column; the `#` corner selects the whole page. The click is
  /// not swallowed, so a data column still sorts on the same click.
  ///
  /// The type is not part of `Column::name`: the accessible label, the sort key, the pin sets
  /// and the "copy field name" menu all want the bare name.
  fn render_th(
    &mut self,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    let selected = self
      .selection
      .filter(|selection| selection.header && selection.contains(0, col_ix));

    let body = match Self::data_col(col_ix).and_then(|data_ix| self.data.column_name(data_ix)) {
      // Index gutter header (`#`): no type of its own.
      None => div()
        .w_full()
        .child(SharedString::from("#"))
        .into_any_element(),
      Some(name) => {
        let muted = cx.theme().muted_foreground;
        div()
          .w_full()
          .min_w_0()
          .flex()
          .flex_col()
          .justify_center()
          .gap(px(HEADER_LINE_GAP))
          .child(
            div()
              .min_w_0()
              .truncate()
              .child(SharedString::from(name.to_string())),
          )
          .when_some(self.header_type(col_ix), |this, type_hint| {
            this.child(
              div()
                .min_w_0()
                .truncate()
                .text_size(HEADER_TYPE_SIZE)
                .text_color(muted)
                .child(SharedString::from(type_hint)),
            )
          })
          .into_any_element()
      }
    };

    div()
      .id(("grid-header", col_ix))
      // Fills the header band, so the tint is as tall as the column below it.
      .w_full()
      .h_full()
      .flex()
      .items_center()
      .when_some(selected, |this, _selection| {
        // The header is the one place the wash has to be poured from here, because the body
        // cells' rectangle ends at the first row. It bleeds left over the cell padding and right
        // past the sort-arrow lane (8 px + the 16 px arrow), so the tint starts and ends on the
        // column's own edges rather than on the label's box - a narrower floating tile in a band
        // of equal-width cells was exactly what made a selected column look foreign. What it
        // overshoots on a header without an arrow (the `#` corner) is clipped by the cell.
        this.child(
          div()
            .id(("grid-header-fill", col_ix))
            .test_support()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-CELL_PAD_X))
            .right(px(-(CELL_PAD_X + SORT_ICON)))
            .bg(theme::selection_fill(cx)),
        )
      })
      .child(body)
      // Press / drag / release on the band: the header is the column selector, the way the
      // gutter is the row selector. No `on_click` - the selection starts on press, which is both
      // immediate feedback and the only way a sideways drag can widen it.
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |table, event: &MouseDownEvent, window, cx| {
          window.focus(&table.focus_handle(cx), cx);
          table
            .delegate_mut()
            .press_header(col_ix, event.modifiers.shift, cx);
        }),
      )
      .on_mouse_move(cx.listener(move |table, event: &MouseMoveEvent, _, cx| {
        if event.pressed_button == Some(MouseButton::Left) {
          table.delegate_mut().drag_header(col_ix, cx);
        }
      }))
      .on_mouse_up(
        MouseButton::Left,
        cx.listener(|table, _, _, _| table.delegate_mut().release()),
      )
      .into_any_element()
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
    let muted = cx.theme().muted_foreground;

    // Quiet, tabular row number. Muted like the null marker so it never competes with data.
    let content = if col_ix == INDEX_COL {
      div()
        .text_color(muted)
        .child(SharedString::from(self.row_number(row_ix).to_string()))
        .into_any_element()
    } else {
      let cell = Self::data_col(col_ix)
        .and_then(|data_ix| self.data.column(data_ix))
        .map(|array| format_cell(array, row_ix, self.format));

      match cell {
        // The old version rendered nulls as a grey `<null>`, distinct from the string "null".
        Some(cell) if cell.is_null => div()
          .text_color(muted.opacity(0.7))
          .child(cell.text)
          .into_any_element(),
        Some(cell) => div().child(cell.text).into_any_element(),
        None => div().into_any_element(),
      }
    };

    let selected = self
      .selection
      .is_some_and(|selection| selection.contains(row_ix, col_ix));

    div()
      .id(cell_element_id(row_ix, col_ix))
      // Fills the cell's content box: the selection rectangle grows back over the cell padding,
      // so its size is `this box + padding`, which only adds up to the cell box when this element
      // is as tall as the content area.
      .w_full()
      .h_full()
      .when(selected, |this| {
        this.child(self.selection_overlay(row_ix, col_ix, cx))
      })
      .child(content)
      // A press both starts the selection and gives the table focus: `Ctrl-C` is bound to the
      // `DataTable` key context, so a grid nobody has clicked into would copy nothing.
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |table, event: &MouseDownEvent, window, cx| {
          window.focus(&table.focus_handle(cx), cx);
          table
            .delegate_mut()
            .press(row_ix, col_ix, event.modifiers.shift, cx);
        }),
      )
      // Right click selects what it is about to act on, the way a desktop grid does; Kit's own
      // right-click handler (which feeds `context_menu`) runs after this one.
      .on_mouse_down(
        MouseButton::Right,
        cx.listener(move |table, _: &MouseDownEvent, _, cx| {
          table.delegate_mut().press_right(row_ix, col_ix, cx);
        }),
      )
      // Dragging paints over the cells the pointer crosses, so each cell reports its own
      // hovered position while the button is held.
      .on_mouse_move(cx.listener(move |table, event: &MouseMoveEvent, _, cx| {
        if event.pressed_button == Some(MouseButton::Left) {
          table.delegate_mut().drag_to(row_ix, col_ix, cx);
        }
      }))
      .on_mouse_up(
        MouseButton::Left,
        cx.listener(|table, _, _, _| table.delegate_mut().release()),
      )
      .into_any_element()
  }

  fn context_menu(
    &mut self,
    row_ix: usize,
    menu: PopupMenu,
    _window: &mut Window,
    cx: &mut Context<TableState<Self>>,
  ) -> PopupMenu {
    // Kit sends header right-clicks through this same hook and marks them with
    // `row_ix == usize::MAX`; which column was hit comes from `right_clicked_cell`.
    let clicked = cx.entity().read(cx).right_clicked_cell();
    let grid = cx.entity();

    if row_ix == usize::MAX {
      let Some(column) = clicked
        .and_then(|(_, col)| Self::data_col(col))
        .and_then(|data_col| self.data.column_name(data_col))
        .map(str::to_string)
      else {
        // The `#` corner has nothing to name or pin.
        return menu;
      };

      // The old header menu: copy field name, pin left, pin right, clear pins.
      return menu
        .item(
          PopupMenuItem::new(self.locale.text(Text::CopyFieldName)).on_click({
            let column = column.clone();
            move |_, _, cx: &mut App| {
              cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(column.clone()));
            }
          }),
        )
        .separator()
        .item(
          PopupMenuItem::new(self.locale.text(Text::PinToLeft)).on_click({
            let grid = grid.clone();
            let column = column.clone();
            move |_, _, cx: &mut App| {
              grid.update(cx, |state, cx| {
                state.delegate_mut().toggle_pin(&column, PinSide::Left);
                cx.notify();
              });
            }
          }),
        )
        .item(
          PopupMenuItem::new(self.locale.text(Text::PinToRight)).on_click({
            let grid = grid.clone();
            let column = column.clone();
            move |_, _, cx: &mut App| {
              grid.update(cx, |state, cx| {
                state.delegate_mut().toggle_pin(&column, PinSide::Right);
                cx.notify();
              });
            }
          }),
        )
        .item(
          PopupMenuItem::new(self.locale.text(Text::ClearPinned)).on_click({
            let grid = grid.clone();
            move |_, _, cx: &mut App| {
              grid.update(cx, |state, cx| {
                state.delegate_mut().toggle_pin("", PinSide::Clear);
                cx.notify();
              });
            }
          }),
        );
    }

    // Body menu: copy whatever is selected, or the right-clicked cell when it sits outside the
    // block (right-click does not move the selection).
    menu
      .item(PopupMenuItem::new(self.locale.text(Text::Copy)).on_click({
        let grid = grid.clone();
        move |_, _, cx: &mut App| {
          grid.update(cx, |state, cx| {
            state.delegate().dispatch(
              GridRequest::CopySelection {
                as_csv: false,
                cell: clicked,
              },
              cx,
            );
          });
        }
      }))
      .item(
        PopupMenuItem::new(self.locale.text(Text::CopyAsCsv)).on_click({
          let grid = grid.clone();
          move |_, _, cx: &mut App| {
            grid.update(cx, |state, cx| {
              state.delegate().dispatch(
                GridRequest::CopySelection {
                  as_csv: true,
                  cell: clicked,
                },
                cx,
              );
            });
          }
        }),
      )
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
  measure_text_at(text, CELL_FONT_SIZE, text_system)
}

/// [`measure_text`] at a caller-chosen size (the header's type hint is smaller than a cell).
fn measure_text_at(text: &str, size: Pixels, text_system: &WindowTextSystem) -> Pixels {
  if text.is_empty() {
    return px(0.);
  }
  let run = TextStyle::default().to_run(text.len());
  text_system
    .layout_line(SharedString::from(text.to_string()), size, &[run], None)
    .width
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::Arc;

  use arrow::array::{Int64Array, StringArray};
  use arrow::datatypes::{DataType, Field, Schema};
  use arrow::record_batch::RecordBatch;
  use gpui_kit::TestAppContext;

  /// One row, so the column width is decided by the header rather than by the values.
  fn one_row() -> Arc<TableData> {
    let schema = Arc::new(Schema::new(vec![
      Field::new("id", DataType::Int64, true),
      Field::new("created_time", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
      schema,
      vec![
        Arc::new(Int64Array::from(vec![1])),
        Arc::new(StringArray::from(vec!["2026-01-01"])),
      ],
    )
    .expect("构建测试批次");
    Arc::new(TableData {
      batch,
      total: 1,
      sql: None,
      elapsed_ms: 0,
    })
  }

  /// One rectangle serves every gesture; only the two gestures that select a *column* put the
  /// header band inside the block, and no property of the rectangle's extent can stand in for
  /// that bit (see `GridSelection::header`).
  #[test]
  fn the_selection_rectangle_covers_all_four_gestures() {
    // A drag up-left from (2,3) to (0,1) is the same block as the other way round.
    let block = GridSelection::between((2, 3), (0, 1));
    assert_eq!(
      block,
      GridSelection {
        rows: (0, 2),
        cols: (1, 3),
        header: false,
      }
    );
    assert!(block.contains(1, 2));
    assert!(!block.contains(3, 2));

    // Header click: one column, full height, header included.
    let column = GridSelection {
      rows: (0, 2),
      cols: (2, 2),
      header: true,
    };
    assert!(
      column.header && column.contains(0, 2),
      "表头条必须连表头一起选中"
    );

    // A drag that happens to cover every row is *not* a column selection: same extent, no
    // header. This is the case a derived flag gets wrong, and with it the clipboard would grow
    // a name line nobody asked for.
    let dragged = GridSelection::between((0, 2), (2, 2));
    assert_eq!(dragged.rows, column.rows);
    assert!(!dragged.header, "拖到底不算选中整列");

    // Row-number click: full width, one row, header not involved.
    let row = GridSelection {
      rows: (1, 1),
      cols: (0, 3),
      header: false,
    };
    assert_eq!(row.cols, (0, 3));

    // `#` corner: every row, every column, header included.
    let page = GridSelection {
      rows: (0, 2),
      cols: (0, 3),
      header: true,
    };
    assert!(page.header);
    assert_eq!((page.rows, page.cols), (column.rows, (0, 3)));
  }

  /// Copying drops the `#` gutter: a spreadsheet must not receive a row counter as its first
  /// column, and every other column would shift one to the right.
  #[test]
  fn copying_a_block_skips_the_row_numbers() {
    let (rows, cols) = copy_rect(GridSelection {
      rows: (1, 3),
      cols: (0, 2),
      header: false,
    });
    assert_eq!(rows, vec![1, 2, 3]);
    assert_eq!(cols, vec![0, 1], "委托列 1..=2 就是数据列 0..=1");
  }

  /// The header stacks the name over the type, so the column must be as wide as the *wider*
  /// line, not the sum: before this, the width came from the name alone and the type line was
  /// clipped to `VARCH…` - the same failure as a truncated cell, one line lower.
  ///
  /// The test also pins the index mapping: `measure_column` works on data indices while
  /// `render_th` gets delegate indices, and mixing them measures the neighbouring column's type.
  #[gpui_kit::test]
  fn the_header_width_covers_the_wider_line(cx: &mut TestAppContext) {
    let delegate = DataGridDelegate::new(one_row(), FormatConfig::default(), None, Locale::ZhHans);

    let (with_hint, name_only, type_only) = cx.update(|cx| {
      let text_system = WindowTextSystem::new(cx.text_system().clone());
      let name_only = measure_text("created_time", &text_system) + CELL_CHROME;
      let type_only = measure_text_at("VARCHAR", HEADER_TYPE_SIZE, &text_system) + CELL_CHROME;
      // Column 0 is the index gutter, so `created_time` is delegate column 2.
      let with_hint = TableDelegate::column(&delegate, 2, cx).width;
      (with_hint, name_only, type_only)
    });

    assert!(
      with_hint + px(0.5) >= name_only.max(type_only),
      "表头要放得下更长的那一行: 名字 {name_only:?} / 类型 {type_only:?}, 实际 {with_hint:?}"
    );
    assert!(
      with_hint < name_only + type_only,
      "两行是上下叠的, 宽度不该把两行加起来: {with_hint:?} vs {name_only:?} + {type_only:?}"
    );
  }

  /// The type line only exists if the band is tall enough to hold both lines; at the body
  /// row's 32 px it would be clipped away, which reads as "the type is missing again".
  #[test]
  fn the_header_band_fits_both_lines() {
    // Two text lines, golden-ratio line height rounded (14 px -> 23, 10.5 px -> 17).
    let two_lines = px(23.) + px(HEADER_LINE_GAP) + px(17.);
    assert!(
      HEADER_ROW_HEIGHT >= two_lines,
      "表头高度 {HEADER_ROW_HEIGHT:?} 放不下名字 + 类型两行({two_lines:?})"
    );
  }
}
