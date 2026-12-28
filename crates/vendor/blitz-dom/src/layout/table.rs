use blitz_traits::node_id::NodeId;
use std::{ops::Range, sync::Arc};
use style::logical_geometry::WritingMode;
use style::properties::ComputedValues;
use stylo_taffy::CopyStyleGetters;

use atomic_refcell::AtomicRefCell;
use markup5ever::local_name;
use style::properties::style_structs::Border;
use style::servo_arc::Arc as ServoArc;
use style::typed_om::NumericBaseType;
use style::values::computed::calc::CalcPercentageLeaf;
use style::values::computed::length_percentage::{
    CalcLengthPercentage, CalcNode, ComputedLeaf, Unpacked as UnpackedLengthPercentage,
};
use style::values::computed::{Length, LengthPercentage};
use style::values::generics::Optional;
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use style::{
    Atom, computed_values::border_collapse::T as BorderCollapse,
    computed_values::table_layout::T as TableLayout, values::computed::BorderStyle,
};
use style_traits::values::specified::AllowedNumericType;
use taffy::{
    CalcHandle, DetailedGridInfo, LayoutPartialTree as _, ResolveOrZero, TrackSizingFunction,
    style_helpers,
};

use crate::BaseDocument;
use crate::layout::LayoutPassState;

use super::damage::{CONSTRUCT_BOX, CONSTRUCT_DESCENDENT, CONSTRUCT_FC};
use super::resolve_calc_value;

pub struct TableTreeWrapper<'a, 'doc> {
    pub(crate) doc: &'a mut LayoutPassState<'doc>,
    pub(crate) ctx: Arc<TableContext>,
    /// Krate patch: the table's grid style with the column tracks set to the
    /// widths of the auto table layout for this pass
    pub(crate) style_override: Option<taffy::Style<Atom>>,
}

// Deliberately not `Clone`: `style` may hold raw pointers into `calc_values`.
#[derive(Debug)]
pub struct TableContext {
    pub style: taffy::Style<Atom>,
    pub cells: Vec<TableCell>,
    /// Absolutely positioned descendants of the table's row groups and rows (and of the
    /// table itself). They take no part in the table grid.
    pub oof_children: Vec<(NodeId, taffy::Position)>,
    pub rows: Vec<TableRow>,
    pub columns: Vec<TableColumn>,
    pub computed_grid_info: AtomicRefCell<Option<DetailedGridInfo<Atom>>>,
    pub border_style: Option<ServoArc<Border>>,
    pub border_collapse: BorderCollapse,
    /// Krate patch: whether the fixed table layout algorithm applies. Otherwise
    /// the column widths come from `auto_column_widths`.
    pub is_fixed: bool,
    /// Krate patch: in the collapsed borders model, the border each cell ends
    /// up with on each side, parallel to `cells`.
    pub collapsed_borders: Vec<CollapsedBorders>,
    /// Krate patch: index into `cells` by node
    pub cell_index: std::collections::HashMap<NodeId, u32>,
    /// Krate patch: the table's captions, laid out as grid items after the
    /// cells: in rows of their own above or below the rows of the table,
    /// across all columns and out to the table's border edge.
    pub captions: Vec<TableCaption>,
    top_captions: usize,
    /// Backing storage for `calc()` track sizes synthesised by the table layout code.
    /// Taffy stores calc values as raw pointers, so these must outlive the `style`.
    #[allow(dead_code)]
    calc_values: Vec<LengthPercentage>,
}

// #[derive(Debug, Clone, Eq, PartialEq)]
// pub enum TableItemKind {
//     Row,
//     Cell,
// }

#[derive(Debug, Clone)]
pub struct TableCell {
    // kind: TableItemKind,
    pub node_id: NodeId,
    /// Index (into `TableContext::rows`) of the row the cell originates in
    pub row: u16,
    /// Index of the column the cell originates in
    pub column: u16,
    /// Krate patch: the number of columns and rows the cell spans
    pub colspan: u16,
    pub rowspan: u16,
    /// Krate patch: the cell's own border widths (zero for `none` and `hidden`)
    own_border: taffy::Rect<f32>,
    /// Krate patch: the cell's specified width as a border-box length or a
    /// fraction of the table width
    specified_width: SpecifiedWidth,
    style: taffy::Style<Atom>,
}

/// Krate patch: a `<caption>` (`display: table-caption`).
#[derive(Debug, Clone)]
pub struct TableCaption {
    pub node_id: NodeId,
    style: taffy::Style<Atom>,
}

/// Krate patch: a width specified on a cell, as the auto table layout uses it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpecifiedWidth {
    Auto,
    /// A border-box width in CSS pixels
    Length(f32),
    /// A fraction of the table's width
    Percent(f32),
}

/// Krate patch: one side of a box that takes part in border collapsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderSide {
    Top,
    Right,
    Bottom,
    Left,
}

/// Krate patch: the collapsed border on each side of a cell: its full width and
/// the box (cell, row or table) and side whose border won there and gives the
/// colour. The cell's used border is half of the width; the other half
/// belongs to the neighbour, or lies outside the table at an outer edge.
#[derive(Debug, Clone, Copy)]
pub struct CollapsedBorders {
    pub width: taffy::Rect<f32>,
    pub owner: taffy::Rect<(NodeId, BorderSide)>,
}

/// Tracks the current column position while walking the table's cells, so that
/// cells are assigned the same columns Taffy's dense auto-placement will give them
/// (skipping columns still occupied by rowspan cells from earlier rows).
#[derive(Debug, Default)]
struct ColumnCursor {
    /// The column the next cell in the current row will be placed in
    col: u16,
    /// The total number of columns seen so far
    num_columns: u16,
    /// For each column, the number of further rows it is occupied by a rowspan cell
    rowspans: Vec<u16>,
}

impl ColumnCursor {
    fn start_row(&mut self) {
        self.col = 0;
        for remaining in self.rowspans.iter_mut() {
            *remaining = remaining.saturating_sub(1);
        }
    }

    /// Advance past occupied columns, returning the column of the next cell
    fn next_free(&mut self) -> u16 {
        while self.rowspans.get(self.col as usize).is_some_and(|r| *r > 0) {
            self.col += 1;
        }
        self.col
    }

    fn place(&mut self, colspan: u16, rowspan: u16) {
        let end = self.col + colspan;
        if self.rowspans.len() < end as usize {
            self.rowspans.resize(end as usize, 0);
        }
        // Krate patch: counted in rows including this one (`start_row` takes
        // one off at the start of the next row). Upstream stored `rowspan - 1`,
        // which freed the columns of a two-row cell one row early, so cells of
        // the next row were recorded in the wrong column.
        for remaining in &mut self.rowspans[self.col as usize..end as usize] {
            *remaining = rowspan;
        }
        self.col = end;
        self.num_columns = self.num_columns.max(end);
    }
}

#[derive(Debug, Clone)]
pub struct TableColumn {
    pub node_id: NodeId,
    /// The column group (if any) that contains the column
    pub group: Option<NodeId>,
}

#[derive(Debug, Clone)]
pub struct TableRow {
    // kind: TableItemKind,
    pub node_id: NodeId,
    /// The row group (if any) that contains the row
    pub group: Option<NodeId>,
    /// The row's specified `height`, if it is a length
    pub height: Option<f32>,
    /// Whether the row or any cell originating in it (and spanning only this row) has a
    /// specified length `height`. Such rows do not receive excess table height when there
    /// are unconstrained rows to receive it instead.
    pub is_constrained: bool,
    /// Krate patch: a box that is no table part and in no row has one of its
    /// own, which is not a box: `node_id` is that of the box.
    pub anonymous: bool,
}

/// The used width of one border side: border widths are not adjusted for
/// border-style in computed styles, so a border with `none`/`hidden` style
/// must be treated as zero-width.
/// The writing mode the table's grid runs in (the table's own)
#[cfg_attr(not(feature = "writing-mode"), allow(unused_variables))]
fn table_wm(doc: &BaseDocument, table_root_node_id: NodeId) -> WritingMode {
    #[cfg(feature = "writing-mode")]
    {
        if doc.try_root_element().map(|root| root.id) == Some(table_root_node_id) {
            doc.root_layout_wm(table_root_node_id)
        } else {
            doc.nodes[table_root_node_id].writing_mode()
        }
    }
    #[cfg(not(feature = "writing-mode"))]
    {
        WritingMode::empty()
    }
}

/// Convert a table part's style into the table's writing mode
fn table_taffy_style(style: &ComputedValues, table_wm: WritingMode) -> taffy::Style<Atom> {
    stylo_taffy::to_taffy_style_in(style, table_wm)
}

fn side_width(width: app_units::Au, style: BorderStyle) -> f32 {
    if style.none_or_hidden() {
        0.0
    } else {
        width.to_f32_px()
    }
}

/// Build a `calc(<percent> + <length>)` track sizing function. The calc value is
/// boxed and stored in `calc_values` so that the raw pointer Taffy holds stays valid.
fn percent_plus_length(
    calc_values: &mut Vec<LengthPercentage>,
    percent: f32,
    length: f32,
) -> TrackSizingFunction {
    let node = CalcNode::Sum(
        vec![
            CalcNode::Leaf(ComputedLeaf::Percentage(CalcPercentageLeaf::new(
                percent,
                Optional::Some(NumericBaseType::Length),
            ))),
            CalcNode::Leaf(ComputedLeaf::Length(Length::new(length))),
        ]
        .into(),
    );
    let value = LengthPercentage::new_calc(node, AllowedNumericType::NonNegative);
    let dim = match value.unpack() {
        UnpackedLengthPercentage::Calc(calc) => {
            let ptr = calc as *const CalcLengthPercentage as *const ();
            // SAFETY: the pointer targets the heap allocation owned by `value`, which
            // is kept alive by `calc_values` for as long as the TableContext exists.
            unsafe {
                taffy::Dimension::from_raw(taffy::CompactLength::calc(CalcHandle::from_ptr(ptr)))
            }
        }
        UnpackedLengthPercentage::Length(len) => style_helpers::length(len.px()),
        UnpackedLengthPercentage::Percentage(p) => style_helpers::percent(p.0),
    };
    calc_values.push(value);
    dim.into()
}

pub(crate) fn build_table_context(
    doc: &mut BaseDocument,
    table_root_node_id: NodeId,
    out: &mut super::construct::LayoutChildren,
) -> (TableContext, Vec<NodeId>) {
    let mut cells: Vec<TableCell> = Vec::new();
    let mut oof_children: Vec<(NodeId, taffy::Position)> = Vec::new();
    let mut rows: Vec<TableRow> = Vec::new();
    let mut row = 0u16;
    let mut cursor = ColumnCursor::default();

    let wm = table_wm(doc, table_root_node_id);
    let root_node = &mut doc.nodes[table_root_node_id];

    let children = root_node.take_flat_children();

    let Some(stylo_styles) = root_node.primary_styles() else {
        panic!("Ignoring table because it has no styles");
    };

    let mut style = table_taffy_style(&stylo_styles, wm);
    style.item_is_table = true;
    // Use `dense` row-flow so that each cell scans the row from its
    // leftmost column for the first free track. Without `dense`,
    // `place_definite_secondary_axis_item` keeps a per-item secondary
    // cursor across rows, which means cells in later rows do not
    // backfill columns freed up by rowspan cells from earlier rows.
    style.grid_auto_flow = taffy::GridAutoFlow::RowDense;
    style.grid_auto_columns = Vec::new();
    style.grid_auto_rows = Vec::new();

    // The fixed table layout algorithm only applies when the table has a non-auto width
    let is_fixed = match stylo_styles.clone_table_layout() {
        TableLayout::Fixed => !style.size.width.is_auto(),
        TableLayout::Auto => false,
    };

    let border_collapse = stylo_styles.clone_border_collapse();
    let border_spacing = stylo_styles.clone_border_spacing().0;

    drop(stylo_styles);

    let mut columns: Vec<TableColumn> = Vec::new();
    let mut column_sizes: Vec<taffy::TrackSizingFunction> = Vec::new();
    for child_id in children.iter().copied() {
        collect_columns(doc, child_id, wm, &mut columns, &mut column_sizes);
    }
    // Percentage column widths only take effect in the fixed table layout algorithm
    if !is_fixed {
        for column in column_sizes.iter_mut() {
            if column.max.into_raw().tag() == taffy::CompactLength::PERCENT_TAG {
                *column = style_helpers::auto();
            }
        }
    }
    let mut first_cell_border: Option<ServoArc<Border>> = None;
    // Percentage widths set on first-row cells: (column index, percentage, padding + border)
    let mut percent_columns: Vec<(u16, f32, f32)> = Vec::new();
    let mut calc_values: Vec<LengthPercentage> = Vec::new();
    // Header row groups are laid out before other rows, and footer row groups after
    let row_group_order = |doc: &BaseDocument, child_id: NodeId| -> u8 {
        let display = doc.nodes[child_id]
            .primary_styles()
            .map(|s| s.clone_display());
        match display.map(|d| d.inside()) {
            Some(DisplayInside::TableHeaderGroup) => 0,
            Some(DisplayInside::TableFooterGroup) => 2,
            _ => 1,
        }
    };
    for order in 0..3 {
        let mut anonymous = None;
        for child_id in children.iter().copied() {
            if row_group_order(doc, child_id) != order {
                continue;
            }
            // Krate patch: positioning blockifies a table section. Consecutive
            // out-of-flow children share an anonymous cell. Its row still has
            // border spacing or collapsed edges, and anchors the static position.
            let child = &doc.nodes[child_id];
            if !child.is_element() {
                continue;
            }
            let positioned = child.primary_styles().is_some_and(|s| {
                !matches!(s.clone_display().inside(), DisplayInside::None | DisplayInside::Contents)
                    && s.clone_position().is_absolutely_positioned()
            });
            let child_id = if positioned {
                if let Some(cell) = anonymous {
                    doc.nodes[cell].children.push(child_id);
                    continue;
                }
                let cell = out.allocate_anonymous_block(table_root_node_id, doc);
                doc.nodes[cell].children.push(child_id);
                anonymous = Some(cell);
                cell
            } else {
                anonymous = None;
                child_id
            };
            collect_table_cells(
                doc,
                child_id,
                wm,
                is_fixed,
                border_collapse,
                &mut row,
                &mut cursor,
                &mut cells,
                &mut oof_children,
                &mut rows,
                &mut column_sizes,
                &mut first_cell_border,
                &mut percent_columns,
            );
        }
    }
    let remaining_column = if is_fixed {
        style_helpers::minmax(style_helpers::length(0.0), style_helpers::fr(1.0))
    } else {
        style_helpers::auto()
    };
    // Trailing `<col>` columns which contain no cells and have no definite width
    // (i.e. would be zero-width) are dropped, so they don't add border-spacing.
    while column_sizes.len() > cursor.num_columns as usize
        && column_sizes
            .last()
            .is_some_and(|c| c.min.into_raw().tag() == taffy::CompactLength::AUTO_TAG)
    {
        column_sizes.pop();
        columns.pop();
    }
    let num_columns = cursor.num_columns.max(column_sizes.len() as u16);
    column_sizes.resize(num_columns as usize, remaining_column);
    if is_fixed {
        // In the fixed table layout algorithm, percentage column widths resolve against
        // the table's content width minus the horizontal border-spacing between columns,
        // whereas Taffy resolves percentage tracks against the container's inner width
        // (from which only the outer border-spacing has been removed via padding). Fold
        // the inner border-spacing into the percentage using `calc(N% - N * spacing)`.
        let spacing_x = match border_collapse {
            BorderCollapse::Separate => border_spacing.width.px(),
            BorderCollapse::Collapse => 0.0,
        };
        let inner_spacing = spacing_x * num_columns.saturating_sub(1) as f32;
        let mut percent_track = |percent: f32, extra: f32| -> TrackSizingFunction {
            let extra = extra - percent * inner_spacing;
            if extra == 0.0 {
                style_helpers::percent(percent)
            } else {
                percent_plus_length(&mut calc_values, percent, extra)
            }
        };

        for column in column_sizes.iter_mut() {
            if column.max.is_auto() {
                *column = remaining_column;
            } else if column.max.into_raw().tag() == taffy::CompactLength::PERCENT_TAG {
                *column = percent_track(column.max.into_raw().value(), 0.0);
            }
        }

        // Percentage widths on cells apply to the cell's content box, so the
        // cell's horizontal padding and border must be added to the column width.
        for (col_idx, percent, extra) in percent_columns {
            if let Some(column) = column_sizes.get_mut(col_idx as usize) {
                *column = percent_track(percent, extra);
            }
        }
    }

    style.grid_template_columns = column_sizes.into_iter().map(|dim| dim.into()).collect();
    // A row's `height` is a minimum: the row grows to fit the content of its cells.
    // Excess table height is distributed to unconstrained rows (via the stretching of
    // `auto` tracks) if there are any, and to all rows otherwise. So constrained rows
    // use a `max-content` (rather than `auto`) maximum when there are unconstrained rows.
    let has_unconstrained_rows = rows.iter().any(|row| !row.is_constrained);
    style.grid_template_rows = rows
        .iter()
        .map(|row| {
            let min = match row.height {
                Some(height) => style_helpers::length(height),
                None => style_helpers::auto(),
            };
            let max = if row.is_constrained && has_unconstrained_rows {
                style_helpers::max_content()
            } else {
                style_helpers::auto()
            };
            style_helpers::minmax(min, max)
        })
        .collect();

    style.gap = match border_collapse {
        BorderCollapse::Separate => {
            // In the separated borders model, `border-spacing` also applies between
            // the table border and the outermost cells, in addition to between cells.
            let spacing_x = border_spacing.width.px();
            let spacing_y = border_spacing.height.px();
            let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
            style.padding = taffy::Rect {
                left: style_helpers::length(padding.left + spacing_x),
                right: style_helpers::length(padding.right + spacing_x),
                top: style_helpers::length(padding.top + spacing_y),
                bottom: style_helpers::length(padding.bottom + spacing_y),
            };
            taffy::Size {
                width: style_helpers::length(spacing_x),
                height: style_helpers::length(spacing_y),
            }
        }
        // Krate patch: collapsed borders are part of the cells (half each), not
        // gutters between them. See `collapse_borders`.
        BorderCollapse::Collapse => taffy::Size::ZERO.map(style_helpers::length),
    };

    let mut collapsed_borders = Vec::new();
    let mut table_used_border = None;
    if border_collapse == BorderCollapse::Collapse {
        let (borders, outer) =
            collapse_borders(doc, table_root_node_id, &cells, &rows, num_columns);
        for (cell, collapsed) in cells.iter_mut().zip(&borders) {
            let half = collapsed.width.map(|w| w / 2.0);
            cell.style.border = half.map(style_helpers::length);
            // A content-box width was turned into a border-box width with the
            // cell's own border; its used border is the collapsed half.
            if let SpecifiedWidth::Length(width) = &mut cell.specified_width {
                if cell.style.box_sizing == taffy::BoxSizing::ContentBox {
                    *width += half.left + half.right
                        - cell.own_border.left
                        - cell.own_border.right;
                }
            }
            if let Some(el) = doc.nodes[cell.node_id].data.downcast_element_mut() {
                el.used_box.border = Some(half);
            }
        }
        collapsed_borders = borders;
        // Half of the outer borders is inside the table's border box; the
        // padding of the table does not apply in this model.
        style.border = outer.map(style_helpers::length);
        style.padding = taffy::Rect::ZERO.map(style_helpers::length);
        table_used_border = Some(outer);
    } else {
        for cell in &cells {
            if let Some(el) = doc.nodes[cell.node_id].data.downcast_element_mut() {
                el.used_box.border = None;
            }
        }
    }
    if let Some(el) = doc.nodes[table_root_node_id].data.downcast_element_mut() {
        el.used_box.border = table_used_border;
        el.used_box.padding = table_used_border.map(|_| taffy::Rect::ZERO);
    }

    // Rows and row groups get their boxes from the cells after layout; they
    // are positioned relative to the table like the cells are.
    for row in &rows {
        doc.nodes[row.node_id]
            .layout_parent
            .set(Some(table_root_node_id));
        if let Some(group) = row.group {
            doc.nodes[group].layout_parent.set(Some(table_root_node_id));
        }
    }

    // Krate patch: so are columns and column groups.
    for column in &columns {
        for id in [Some(column.node_id), column.group].into_iter().flatten() {
            doc.nodes[id].layout_parent.set(Some(table_root_node_id));
        }
    }

    // Krate patch: captions. Each has a grid row of its own, before the rows
    // of the table or after them (`caption-side`), and spans the columns. Its
    // margins take it out to the table's border edge on the sides and on the
    // far side, and stand in for the table's border and padding on the near
    // side, so the caption is outside the table grid as CSS has it while the
    // table's box covers both, as in browsers.
    let mut captions: Vec<TableCaption> = Vec::new();
    let mut bottom_captions: Vec<TableCaption> = Vec::new();
    {
        use style::computed_values::caption_side::T as CaptionSide;
        let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
        let border = style.border.resolve_or_zero(None, resolve_calc_value);
        let spacing_y = style.gap.height.into_raw().value();
        for child_id in children.iter().copied() {
            let child = &doc.nodes[child_id];
            let Some(child_style) = child.primary_styles() else {
                continue;
            };
            if child_style.clone_display().outside() != DisplayOutside::TableCaption
                || child_style.clone_position().is_absolutely_positioned()
            {
                continue;
            }
            let is_bottom = child_style.slow_clone_caption_side() == CaptionSide::Bottom;
            let mut caption_style = table_taffy_style(&child_style, wm);
            let own_margin = caption_style.margin.resolve_or_zero(None, resolve_calc_value);
            let (near, far) = if is_bottom {
                (border.bottom + padding.bottom, border.top + padding.top)
            } else {
                (border.top + padding.top, border.bottom + padding.bottom)
            };
            let _ = far;
            let outward = own_margin_side(is_bottom, own_margin, true) - near;
            let inward = own_margin_side(is_bottom, own_margin, false) + near - spacing_y;
            caption_style.margin = taffy::Rect {
                left: style_helpers::length(own_margin.left - border.left - padding.left),
                right: style_helpers::length(own_margin.right - border.right - padding.right),
                top: style_helpers::length(if is_bottom { inward } else { outward }),
                bottom: style_helpers::length(if is_bottom { outward } else { inward }),
            };
            caption_style.size.width = style_helpers::auto();
            caption_style.grid_column = taffy::Line {
                start: style_helpers::line(1),
                end: style_helpers::span(num_columns.max(1)),
            };
            let caption = TableCaption {
                node_id: child_id,
                style: caption_style,
            };
            if is_bottom {
                bottom_captions.push(caption);
            } else {
                captions.push(caption);
            }
        }
    }
    let top_count = captions.len() as i16;
    if top_count > 0 || !bottom_captions.is_empty() {
        for cell in cells.iter_mut() {
            cell.style.grid_row.start = style_helpers::line(cell.row as i16 + 1 + top_count);
        }
        let caption_row = || style_helpers::minmax(style_helpers::auto(), style_helpers::auto());
        let mut template: Vec<_> = (0..top_count).map(|_| caption_row()).collect();
        template.append(&mut style.grid_template_rows);
        template.extend(bottom_captions.iter().map(|_| caption_row()));
        style.grid_template_rows = template;
        for (index, caption) in captions.iter_mut().enumerate() {
            caption.style.grid_row = taffy::Line {
                start: style_helpers::line(index as i16 + 1),
                end: style_helpers::span(1),
            };
        }
        for (index, caption) in bottom_captions.iter_mut().enumerate() {
            caption.style.grid_row = taffy::Line {
                start: style_helpers::line(top_count + rows.len() as i16 + index as i16 + 1),
                end: style_helpers::span(1),
            };
        }
        captions.append(&mut bottom_captions);
    }

    let cell_index = cells
        .iter()
        .enumerate()
        .map(|(index, cell)| (cell.node_id, index as u32))
        .collect();
    let layout_children = cells
        .iter()
        .map(|cell| cell.node_id)
        .chain(captions.iter().map(|caption| caption.node_id))
        .chain(oof_children.iter().map(|(node_id, _)| *node_id))
        .collect();
    let root_node = &mut doc.nodes[table_root_node_id];
    root_node.put_flat_children(children);

    (
        TableContext {
            style,
            cells,
            oof_children,
            rows,
            columns,
            computed_grid_info: AtomicRefCell::new(None),
            border_collapse,
            border_style: first_cell_border,
            is_fixed,
            collapsed_borders,
            cell_index,
            captions,
            top_captions: top_count as usize,
            calc_values,
        },
        layout_children,
    )
}

/// Krate patch: resolves the collapsed borders model (CSS 2 section 17.6.2)
/// for every cell: at each edge the widest of the borders that meet there
/// wins (the cell's own, the adjacent cell's, the row's at the ends of a row,
/// the table's at the outer edges; the cell wins a tie). Returns the result
/// per cell and the half of the outer borders that is inside the table.
///
/// Not handled: borders of row groups, columns and column groups, and the
/// precedence of border styles (`hidden` only removes a box's own border).
fn collapse_borders(
    doc: &BaseDocument,
    table_id: NodeId,
    cells: &[TableCell],
    rows: &[TableRow],
    num_columns: u16,
) -> (Vec<CollapsedBorders>, taffy::Rect<f32>) {
    let num_rows = rows.len();
    let num_columns = num_columns as usize;
    let box_border = |node_id: NodeId| -> taffy::Rect<f32> {
        doc.nodes[node_id]
            .primary_styles()
            .map(|style| {
                let b = style.get_border();
                taffy::Rect {
                    left: side_width(b.border_left_width.0, b.border_left_style),
                    right: side_width(b.border_right_width.0, b.border_right_style),
                    top: side_width(b.border_top_width.0, b.border_top_style),
                    bottom: side_width(b.border_bottom_width.0, b.border_bottom_style),
                }
            })
            .unwrap_or(taffy::Rect::ZERO)
    };
    let table_border = box_border(table_id);
    let row_borders: Vec<taffy::Rect<f32>> =
        rows.iter().map(|row| box_border(row.node_id)).collect();

    // Which cell covers each slot of the grid
    let mut slots: Vec<Option<usize>> = vec![None; num_rows * num_columns];
    for (index, cell) in cells.iter().enumerate() {
        let row_end = (cell.row as usize + cell.rowspan as usize).min(num_rows);
        let col_end = (cell.column as usize + cell.colspan as usize).min(num_columns);
        for r in cell.row as usize..row_end {
            for c in cell.column as usize..col_end {
                slots[r * num_columns + c].get_or_insert(index);
            }
        }
    }
    let slot = |r: usize, c: usize| slots.get(r * num_columns + c).copied().flatten();

    let mut outer = taffy::Rect::ZERO;
    let mut out = Vec::with_capacity(cells.len());
    for (index, cell) in cells.iter().enumerate() {
        let r0 = cell.row as usize;
        let r1 = (r0 + cell.rowspan as usize).min(num_rows).max(r0 + 1);
        let c0 = cell.column as usize;
        let c1 = (c0 + cell.colspan as usize).min(num_columns).max(c0 + 1);
        let mut best = |own: f32, side: BorderSide| (own, (cell.node_id, side));
        let mut top = best(cell.own_border.top, BorderSide::Top);
        let mut bottom = best(cell.own_border.bottom, BorderSide::Bottom);
        let mut left = best(cell.own_border.left, BorderSide::Left);
        let mut right = best(cell.own_border.right, BorderSide::Right);
        let consider =
            |edge: &mut (f32, (NodeId, BorderSide)), width: f32, node: NodeId, side: BorderSide| {
                if width > edge.0 {
                    *edge = (width, (node, side));
                }
            };

        // Rows: their top and bottom borders run along the cells of the row
        if let Some(row) = rows.get(r0) {
            consider(&mut top, row_borders[r0].top, row.node_id, BorderSide::Top);
            if c0 == 0 {
                consider(&mut left, row_borders[r0].left, row.node_id, BorderSide::Left);
            }
            if c1 == num_columns {
                consider(&mut right, row_borders[r0].right, row.node_id, BorderSide::Right);
            }
        }
        if let Some(row) = rows.get(r1 - 1) {
            consider(&mut bottom, row_borders[r1 - 1].bottom, row.node_id, BorderSide::Bottom);
        }
        // Neighbours above and below
        for c in c0..c1 {
            if r0 > 0 {
                if let Some(other) = slot(r0 - 1, c).filter(|&o| o != index) {
                    let other = &cells[other];
                    consider(&mut top, other.own_border.bottom, other.node_id, BorderSide::Bottom);
                }
                consider(&mut top, row_borders[r0 - 1].bottom, rows[r0 - 1].node_id, BorderSide::Bottom);
            }
            if r1 < num_rows {
                if let Some(other) = slot(r1, c).filter(|&o| o != index) {
                    let other = &cells[other];
                    consider(&mut bottom, other.own_border.top, other.node_id, BorderSide::Top);
                }
                consider(&mut bottom, row_borders[r1].top, rows[r1].node_id, BorderSide::Top);
            }
        }
        // Neighbours to the left and right
        for r in r0..r1 {
            if c0 > 0 {
                if let Some(other) = slot(r, c0 - 1).filter(|&o| o != index) {
                    let other = &cells[other];
                    consider(&mut left, other.own_border.right, other.node_id, BorderSide::Right);
                }
            }
            if c1 < num_columns {
                if let Some(other) = slot(r, c1).filter(|&o| o != index) {
                    let other = &cells[other];
                    consider(&mut right, other.own_border.left, other.node_id, BorderSide::Left);
                }
            }
        }
        // The table's own border at the outer edges
        if r0 == 0 {
            consider(&mut top, table_border.top, table_id, BorderSide::Top);
            outer.top = f32::max(outer.top, top.0 / 2.0);
        }
        if r1 == num_rows {
            consider(&mut bottom, table_border.bottom, table_id, BorderSide::Bottom);
            outer.bottom = f32::max(outer.bottom, bottom.0 / 2.0);
        }
        if c0 == 0 {
            consider(&mut left, table_border.left, table_id, BorderSide::Left);
            outer.left = f32::max(outer.left, left.0 / 2.0);
        }
        if c1 == num_columns {
            consider(&mut right, table_border.right, table_id, BorderSide::Right);
            outer.right = f32::max(outer.right, right.0 / 2.0);
        }
        let _ = &mut best;
        out.push(CollapsedBorders {
            width: taffy::Rect {
                left: left.0,
                right: right.0,
                top: top.0,
                bottom: bottom.0,
            },
            owner: taffy::Rect {
                left: left.1,
                right: right.1,
                top: top.1,
                bottom: bottom.1,
            },
        });
    }
    (out, outer)
}

/// Collect `<col>` elements (and `display: table-column` elements) along with their
/// widths, which take precedence over cell widths in the fixed table layout algorithm.
/// Columns without a specified width are recorded as `auto`.
fn collect_columns(
    doc: &mut BaseDocument,
    node_id: NodeId,
    wm: WritingMode,
    columns: &mut Vec<TableColumn>,
    column_sizes: &mut Vec<TrackSizingFunction>,
) {
    let node = &doc.nodes[node_id];
    if !node.is_element() {
        return;
    }
    let Some(display) = node.display_style() else {
        return;
    };

    match display.inside() {
        DisplayInside::TableColumnGroup => {
            let first_column = columns.len();
            let children = doc.nodes[node_id].take_flat_children();
            for child_id in children.iter().copied() {
                collect_columns(doc, child_id, wm, columns, column_sizes);
                // Krate patch: what is no column in a group of them is no box.
                let column = doc.nodes[child_id]
                    .display_style()
                    .is_some_and(|d| d.inside() == DisplayInside::TableColumn);
                if !column && doc.nodes[child_id].may_have_boxes() {
                    doc.hide_boxes(child_id);
                }
            }
            doc.nodes[node_id].put_flat_children(children);
            for column in &mut columns[first_column..] {
                column.group.get_or_insert(node_id);
            }
        }
        DisplayInside::TableColumn => {
            // Krate patch: nor is anything in a column.
            for child_id in node.flat_children().clone() {
                if doc.nodes[child_id].may_have_boxes() {
                    doc.hide_boxes(child_id);
                }
            }
            let node = &doc.nodes[node_id];
            let style = table_taffy_style(&node.primary_styles().unwrap(), wm);
            let span: u16 = node
                .attr(local_name!("span"))
                .and_then(|val| val.parse::<u16>().ok())
                .map(|v| v.max(1))
                .unwrap_or(1);
            let column: TrackSizingFunction = match style.size.width.tag() {
                taffy::CompactLength::LENGTH_TAG => {
                    // A definite `max-width` clamps the column width; a zero width is treated as auto
                    let mut width = style.size.width.value();
                    if style.max_size.width.into_raw().tag() == taffy::CompactLength::LENGTH_TAG {
                        width = width.min(style.max_size.width.into_raw().value());
                    }
                    if width > 0.0 {
                        style_helpers::length(width)
                    } else {
                        style_helpers::auto()
                    }
                }
                taffy::CompactLength::PERCENT_TAG => {
                    style_helpers::percent(style.size.width.value())
                }
                // Browsers treat calc() widths on columns as auto
                _ => style_helpers::auto(),
            };
            // A definite `min-width` on a column acts as a floor on its width
            let column = match style.min_size.width.into_raw().tag() {
                taffy::CompactLength::LENGTH_TAG if column.max.is_auto() => style_helpers::minmax(
                    style_helpers::length(style.min_size.width.into_raw().value()),
                    style_helpers::auto(),
                ),
                _ => column,
            };
            for _ in 0..span {
                columns.push(TableColumn {
                    node_id,
                    group: None,
                });
                column_sizes.push(column);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_table_cells(
    doc: &mut BaseDocument,
    node_id: NodeId,
    wm: WritingMode,
    is_fixed: bool,
    border_collapse: BorderCollapse,
    row: &mut u16,
    cursor: &mut ColumnCursor,
    cells: &mut Vec<TableCell>,
    oof_children: &mut Vec<(NodeId, taffy::Position)>,
    rows: &mut Vec<TableRow>,
    columns: &mut Vec<TrackSizingFunction>,
    first_cell_border: &mut Option<ServoArc<Border>>,
    percent_columns: &mut Vec<(u16, f32, f32)>,
) {
    let node = &mut doc.nodes[node_id];

    if !node.is_element() && !node.is_anonymous() {
        return;
    }

    let Some(display) = node.display_style() else {
        #[cfg(feature = "tracing")]
        tracing::info!("Ignoring table descendent because it has no styles");
        return;
    };

    // Krate patch: `display: contents` is outside of nothing too, and upstream left
    // out the rows of a row group that has it.
    if display.inside() == DisplayInside::None {
        node.forget_own_box();
        node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
        return;
    }

    // Absolutely positioned boxes are out-of-flow: they are laid out by their containing
    // block rather than as part of the table grid.
    let position = node.primary_styles().unwrap().clone_position();
    if position.is_absolutely_positioned() && display.inside() != DisplayInside::Contents {
        oof_children.push((node_id, stylo_taffy::convert::position(position)));
        return;
    }

    // Krate patch: captions are collected by `build_table_context`.
    if display.outside() == DisplayOutside::TableCaption {
        return;
    }
    // Krate patch: a box inside a table that is not a table part gets an
    // anonymous cell around it (css-tables-3 section 3.7.1), in an anonymous
    // row of its own unless it is in a row: the box is laid out as the cell.
    // Upstream dropped such a box, so `display: table` on a plain wrapper
    // rendered nothing.
    let is_anonymous_cell = matches!(
        display.inside(),
        DisplayInside::Flow
            | DisplayInside::FlowRoot
            | DisplayInside::Flex
            | DisplayInside::Grid
            | DisplayInside::GridLanes
            // Krate patch: a table in a table too (upstream drew nothing of it).
            | DisplayInside::Table
    );
    if is_anonymous_cell {
        let parent_is_row = node
            .parent
            .and_then(|id| doc.nodes[id].display_style())
            .is_some_and(|display| display.inside() == DisplayInside::TableRow);
        if !parent_is_row {
            *row += 1;
            cursor.start_row();
            rows.push(TableRow {
                node_id,
                group: None,
                height: None,
                is_constrained: false,
                anonymous: true,
            });
        }
    }
    let node = &mut doc.nodes[node_id];
    // Krate patch: what is no cell is no box.
    if !is_anonymous_cell && display.inside() != DisplayInside::TableCell {
        node.forget_own_box();
    }

    match display.inside() {
        DisplayInside::TableRowGroup
        | DisplayInside::TableHeaderGroup
        | DisplayInside::TableFooterGroup
        | DisplayInside::Contents => {
            let first_row = rows.len();
            let children = doc.nodes[node_id].take_flat_children();
            for child_id in children.iter().copied() {
                // Krate patch: a box that is no table part is laid out as a
                // cell, and its own boxes are still to be built, as are those
                // of a cell that is in no row.
                let is_box = doc.nodes[child_id].display_style().is_some_and(|d| {
                    matches!(
                        d.inside(),
                        DisplayInside::Flow
                            | DisplayInside::FlowRoot
                            | DisplayInside::Flex
                            | DisplayInside::Grid
                            | DisplayInside::GridLanes
                            | DisplayInside::Table
                            | DisplayInside::TableCell
                    )
                });
                if !is_box {
                    doc.nodes[child_id]
                        .remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
                }
                collect_table_cells(
                    doc,
                    child_id,
                    wm,
                    is_fixed,
                    border_collapse,
                    row,
                    cursor,
                    cells,
                    oof_children,
                    rows,
                    columns,
                    first_cell_border,
                    percent_columns,
                );
            }
            doc.nodes[node_id].put_flat_children(children);
            if display.inside() != DisplayInside::Contents {
                for row in &mut rows[first_row..] {
                    row.group.get_or_insert(node_id);
                }
            }
        }
        DisplayInside::TableRow => {
            node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            *row += 1;
            cursor.start_row();

            let height = node.primary_styles().and_then(|style| {
                let height = stylo_taffy::convert::dimension(style.get_height());
                (height.tag() == taffy::CompactLength::LENGTH_TAG).then(|| height.value())
            });
            rows.push(TableRow {
                node_id,
                group: None,
                height,
                is_constrained: height.is_some(),
                anonymous: false,
            });

            let children = doc.nodes[node_id].take_flat_children();
            for child_id in children.iter().copied() {
                collect_table_cells(
                    doc,
                    child_id,
                    wm,
                    is_fixed,
                    border_collapse,
                    row,
                    cursor,
                    cells,
                    oof_children,
                    rows,
                    columns,
                    first_cell_border,
                    percent_columns,
                );
            }
            doc.nodes[node_id].put_flat_children(children);
        }
        _ if is_anonymous_cell || display.inside() == DisplayInside::TableCell => {
            // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            let stylo_style = &node.primary_styles().unwrap();
            let colspan: u16 = node
                .attr(local_name!("colspan"))
                .and_then(|val| val.parse().ok())
                .unwrap_or(1);
            let rowspan: u16 = node
                .attr(local_name!("rowspan"))
                .and_then(|val| val.parse::<u16>().ok())
                .map(|v| v.clamp(1, 65534))
                .unwrap_or(1);
            let mut style = table_taffy_style(stylo_style, wm);
            let col = cursor.next_free();
            let own_border = {
                let b = stylo_style.get_border();
                taffy::Rect {
                    left: side_width(b.border_left_width.0, b.border_left_style),
                    right: side_width(b.border_right_width.0, b.border_right_style),
                    top: side_width(b.border_top_width.0, b.border_top_style),
                    bottom: side_width(b.border_bottom_width.0, b.border_bottom_style),
                }
            };
            let specified_width = match style.size.width.tag() {
                taffy::CompactLength::LENGTH_TAG => {
                    let len = style.size.width.value();
                    let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
                    SpecifiedWidth::Length(match style.box_sizing {
                        taffy::BoxSizing::ContentBox => {
                            len + padding.left + padding.right + own_border.left + own_border.right
                        }
                        taffy::BoxSizing::BorderBox => len,
                    })
                }
                taffy::CompactLength::PERCENT_TAG => {
                    SpecifiedWidth::Percent(style.size.width.value())
                }
                _ => SpecifiedWidth::Auto,
            };

            // In the collapsed borders model the borders are laid out as gutters between
            // the cells (see the table's `gap`) rather than as part of the cells
            if border_collapse == BorderCollapse::Collapse {
                style.border = taffy::Rect::ZERO.map(style_helpers::length);
            }

            if first_cell_border.is_none() {
                *first_cell_border = Some(stylo_style.clone_border());
            }

            // In the fixed table layout algorithm the widths of columns are not
            // affected by cell contents, so cells must not impose a min-content
            // floor on their tracks.
            if is_fixed {
                style.min_size.width = style_helpers::length(0.0);
            }

            // Column widths from `<col>` elements take precedence over cell widths
            let col_needs_width =
                (col as usize) >= columns.len() || columns[col as usize].max.is_auto();
            if *row == 1 && col_needs_width {
                let column: TrackSizingFunction = match style.size.width.tag() {
                    taffy::CompactLength::LENGTH_TAG => {
                        let len = style.size.width.value();
                        let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
                        let border = style.border.resolve_or_zero(None, resolve_calc_value);
                        match style.box_sizing {
                            taffy::BoxSizing::ContentBox => style_helpers::length(
                                len + padding.left + padding.right + border.left + border.right,
                            ),
                            taffy::BoxSizing::BorderBox => style_helpers::length(len),
                        }
                    }
                    taffy::CompactLength::PERCENT_TAG => {
                        if is_fixed {
                            let extra = match style.box_sizing {
                                taffy::BoxSizing::ContentBox => {
                                    let padding =
                                        style.padding.resolve_or_zero(None, resolve_calc_value);
                                    let border =
                                        style.border.resolve_or_zero(None, resolve_calc_value);
                                    padding.left + padding.right + border.left + border.right
                                }
                                taffy::BoxSizing::BorderBox => 0.0,
                            };
                            // Resolved in `build_table_context` once the column count is known
                            percent_columns.push((col, style.size.width.value(), extra));
                            style_helpers::percent(style.size.width.value())
                        } else {
                            style_helpers::auto()
                        }
                    }
                    taffy::CompactLength::AUTO_TAG => style_helpers::auto(),
                    // Dimension values are always length, percentage, auto or calc(),
                    // so any other tag is a calc() value. Pass it through so that
                    // Taffy resolves it against the table's inner width.
                    _ => style.size.width.into(),
                };
                if (col as usize) < columns.len() {
                    if !column.max.is_auto() {
                        columns[col as usize] = column;
                    }
                } else {
                    columns.resize(col as usize, style_helpers::auto());
                    columns.push(column);
                }
            }

            // The margin properties do not apply to table-internal elements
            style.margin = taffy::Rect::ZERO.map(style_helpers::length);

            // Let Taffy auto-place the column. Combined with
            // `grid_auto_flow: RowDense` set on the table root, each cell
            // scans from the first track in its row for a free position,
            // which makes cells automatically skip columns occupied by
            // rowspan cells from earlier rows.
            style.grid_column = taffy::Line {
                start: style_helpers::auto(),
                end: style_helpers::span(colspan),
            };
            style.grid_row = taffy::Line {
                start: style_helpers::line(*row as i16),
                end: style_helpers::span(rowspan),
            };
            if rowspan == 1 && style.size.height.tag() == taffy::CompactLength::LENGTH_TAG {
                if let Some(row) = rows.last_mut() {
                    row.is_constrained = true;
                }
            }

            style.size.width = style_helpers::auto();
            cells.push(TableCell {
                node_id,
                row: row.saturating_sub(1),
                column: col,
                colspan: colspan.max(1),
                rowspan,
                own_border,
                specified_width,
                style,
            });

            cursor.place(colspan, rowspan);
        }
        DisplayInside::Flow
        | DisplayInside::FlowRoot
        | DisplayInside::Flex
        | DisplayInside::Grid
        | DisplayInside::GridLanes => {
            node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            // Probably a table caption: ignore
            // println!(
            //     "Warning: ignoring non-table typed descendent of table ({:?})",
            //     display.inside()
            // );
        }
        DisplayInside::TableColumnGroup | DisplayInside::TableColumn => {
            // Krate patch: a column is no box.
            node.forget_own_box();
            node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            //Ignore
        }
        DisplayInside::None => {
            node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            // Ignore
        }
        // Handled by the guarded arm above
        DisplayInside::TableCell | DisplayInside::Table => {}
    }
}

pub struct RangeIter(Range<usize>);

impl Iterator for RangeIter {
    type Item = taffy::NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(taffy::NodeId::from)
    }
}

impl taffy::TraversePartialTree for TableTreeWrapper<'_, '_> {
    type ChildIter<'a>
        = RangeIter
    where
        Self: 'a;

    #[inline(always)]
    fn child_ids(&self, _node_id: taffy::NodeId) -> Self::ChildIter<'_> {
        RangeIter(0..self.ctx.grid_item_count())
    }

    #[inline(always)]
    fn child_count(&self, _node_id: taffy::NodeId) -> usize {
        self.ctx.grid_item_count()
    }

    #[inline(always)]
    fn get_child_id(&self, _node_id: taffy::NodeId, index: usize) -> taffy::NodeId {
        index.into()
    }
}
impl taffy::TraverseTree for TableTreeWrapper<'_, '_> {}

impl taffy::LayoutPartialTree for TableTreeWrapper<'_, '_> {
    type CoreContainerStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    type CustomIdent = Atom;

    fn get_core_container_style(&self, _node_id: taffy::NodeId) -> &taffy::Style<Atom> {
        self.style_override.as_ref().unwrap_or(&self.ctx.style)
    }

    fn resolve_calc_value(&self, calc: CalcHandle, parent_size: f32) -> f32 {
        resolve_calc_value(calc, parent_size)
    }

    fn set_unrounded_layout(&mut self, node_id: taffy::NodeId, layout: &taffy::Layout) {
        let node_id = crate::taffy_node_id(self.ctx.grid_item(usize::from(node_id)).0);
        self.doc.set_unrounded_layout(node_id, layout)
    }

    fn compute_child_layout(
        &mut self,
        node_id: taffy::NodeId,
        inputs: taffy::tree::LayoutInput,
    ) -> taffy::LayoutOutput {
        let node_id = crate::taffy_node_id(self.ctx.grid_item(usize::from(node_id)).0);
        self.doc.compute_child_layout(node_id, inputs)
    }
}

impl taffy::LayoutGridContainer for TableTreeWrapper<'_, '_> {
    type GridContainerStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    type GridItemStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: taffy::NodeId) -> Self::GridContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_grid_child_style(&self, child_node_id: taffy::NodeId) -> Self::GridItemStyle<'_> {
        self.ctx.grid_item(usize::from(child_node_id)).1
    }

    fn set_detailed_grid_info(
        &mut self,
        _node_id: taffy::NodeId,
        detailed_grid_info: DetailedGridInfo<Atom>,
    ) {
        *self.ctx.computed_grid_info.borrow_mut() = Some(detailed_grid_info);
    }
}

/// Krate patch: a table row outside a table (for example inside a
/// blockified, absolutely positioned row group) generates an anonymous
/// table. Its width shrinks to fit between the cells' intrinsic limits.
pub(super) fn fit_row(
    doc: &mut LayoutPassState<'_>,
    id: taffy::NodeId,
    mut inputs: taffy::LayoutInput,
) -> taffy::LayoutInput {
    let Some(available) = inputs.known_dimensions.width else {
        return inputs;
    };
    let mut measure = |space| {
        let mut probe = inputs;
        probe.known_dimensions.width = None;
        probe.run_mode = taffy::RunMode::ComputeSize;
        probe.axis = taffy::RequestedAxis::Horizontal;
        probe.available_space.width = space;
        taffy::compute_flexbox_layout(doc, id, probe).size.width
    };
    let minimum = measure(taffy::AvailableSpace::MinContent);
    let maximum = measure(taffy::AvailableSpace::MaxContent);
    inputs.known_dimensions.width = Some(available.min(maximum).max(minimum));
    inputs
}

/// Krate patch: how a column takes part in the distribution of the table width.
#[derive(Clone, Copy, PartialEq)]
enum ColumnKind {
    Auto,
    Fixed,
    Percent(f32),
}

impl TableContext {
    /// Krate patch: a table's static position starts inside the table grid,
    /// below the margin boxes of all top captions. Bottom captions are outside
    /// the grid on the other side. Collapse allocates half a border to the
    /// table and the other half to its outer cells.
    pub(crate) fn static_position(
        &self,
        doc: &LayoutPassState<'_>,
        parent_width: Option<f32>,
    ) -> taffy::Point<f32> {
        let padding = self
            .style
            .padding
            .resolve_or_zero(parent_width, resolve_calc_value);
        let border = self
            .style
            .border
            .resolve_or_zero(parent_width, resolve_calc_value);
        let factor = if self.border_collapse == BorderCollapse::Collapse {
            2.0
        } else {
            1.0
        };
        let gap = self.style.gap.height.into_raw().value();
        let mut y = padding.top + border.top * factor;
        for caption in &self.captions[..self.top_captions] {
            let margin = caption
                .style
                .margin
                .resolve_or_zero(parent_width, resolve_calc_value);
            y += doc.nodes[caption.node_id].unrounded_layout().size.height
                + margin.top
                + margin.bottom
                + gap;
        }
        taffy::Point {
            x: padding.left + border.left * factor,
            y,
        }
    }

    /// Krate patch: the grid items of the table: its cells, then its captions.
    fn grid_item_count(&self) -> usize {
        self.cells.len() + self.captions.len()
    }

    fn grid_item(&self, index: usize) -> (NodeId, &taffy::Style<Atom>) {
        match self.cells.get(index) {
            Some(cell) => (cell.node_id, &cell.style),
            None => {
                let caption = &self.captions[index - self.cells.len()];
                (caption.node_id, &caption.style)
            }
        }
    }

    /// Krate patch: the collapsed borders of a cell of this table, if the
    /// table uses the collapsed borders model.
    pub fn collapsed_borders_of(&self, cell: NodeId) -> Option<&CollapsedBorders> {
        self.collapsed_borders
            .get(*self.cell_index.get(&cell)? as usize)
    }

    /// Krate patch: the grid style for one layout pass of a table in the auto
    /// table layout, with the column tracks set to the widths the CSS
    /// algorithm gives (CSS 2 section 17.5.2.2 and css-tables-3 section 3.9).
    ///
    /// Upstream sizes the columns as `auto` grid tracks. A grid grows its
    /// tracks from their min-content sizes by equal amounts and shares free
    /// space equally; a table grows each column in proportion to the
    /// difference between its max-content and min-content widths, and shares
    /// free space in proportion to the max-content widths. The two agree only
    /// when at most one column can change.
    ///
    /// Returns `None` for the fixed table layout and for a table without
    /// columns, which keep the grid tracks of `self.style`.
    pub(crate) fn auto_layout_style(
        &self,
        doc: &mut LayoutPassState<'_>,
        inputs: taffy::LayoutInput,
    ) -> Option<taffy::Style<Atom>> {
        use taffy::{AvailableSpace, MaybeResolve as _, Size};

        let n = self.style.grid_template_columns.len();
        if self.is_fixed || n == 0 || self.cells.is_empty() {
            return None;
        }

        // Content sizes of the cells, padding and border included
        let measure = |doc: &mut LayoutPassState<'_>, node_id: NodeId, width: AvailableSpace| {
            doc.compute_child_layout(
                crate::taffy_node_id(node_id),
                taffy::LayoutInput {
                    known_dimensions: Size::NONE,
                    parent_size: Size::NONE,
                    available_space: Size {
                        width,
                        height: AvailableSpace::MaxContent,
                    },
                    sizing_mode: taffy::SizingMode::ContentSize,
                    run_mode: taffy::RunMode::ComputeSize,
                    axis: taffy::RequestedAxis::Horizontal,
                    vertical_margins_are_collapsible: taffy::Line::FALSE,
                    ..inputs
                },
            )
            .size
            .width
        };
        let sizes: Vec<(f32, f32)> = self
            .cells
            .iter()
            .map(|cell| {
                let min = measure(doc, cell.node_id, AvailableSpace::MinContent);
                let max = match cell.specified_width {
                    SpecifiedWidth::Length(width) => width.max(min),
                    _ => measure(doc, cell.node_id, AvailableSpace::MaxContent).max(min),
                };
                (min, max)
            })
            .collect();

        let gap = self.style.gap.width.into_raw().value();
        let mut min = vec![0.0f32; n];
        let mut max = vec![0.0f32; n];
        let mut kind = vec![ColumnKind::Auto; n];
        for (cell, &(cell_min, cell_max)) in self.cells.iter().zip(&sizes) {
            let c = cell.column as usize;
            if cell.colspan != 1 || c >= n {
                continue;
            }
            min[c] = min[c].max(cell_min);
            max[c] = max[c].max(cell_max);
            match (cell.specified_width, kind[c]) {
                (SpecifiedWidth::Percent(p), ColumnKind::Percent(q)) => {
                    kind[c] = ColumnKind::Percent(p.max(q))
                }
                (SpecifiedWidth::Percent(p), _) => kind[c] = ColumnKind::Percent(p),
                (SpecifiedWidth::Length(_), ColumnKind::Auto) => kind[c] = ColumnKind::Fixed,
                _ => {}
            }
        }
        // A width that a `<col>` gives counts like one of a cell.
        for (c, track) in self.style.grid_template_columns.iter().enumerate() {
            let taffy::GridTemplateComponent::Single(track) = track else {
                continue;
            };
            let width = track.max.into_raw();
            if width.tag() == taffy::CompactLength::LENGTH_TAG && c < n {
                min[c] = min[c].max(width.value());
                max[c] = max[c].max(width.value());
                if matches!(kind[c], ColumnKind::Auto) {
                    kind[c] = ColumnKind::Fixed;
                }
            }
        }
        // A cell that spans columns widens them when it does not fit, in
        // proportion to what they already need.
        for (cell, &(cell_min, cell_max)) in self.cells.iter().zip(&sizes) {
            let c0 = cell.column as usize;
            let c1 = (c0 + cell.colspan as usize).min(n);
            if cell.colspan < 2 || c0 >= c1 {
                continue;
            }
            let gaps = gap * (c1 - c0 - 1) as f32;
            for (widths, needed) in [(&mut min, cell_min), (&mut max, cell_max)] {
                let have: f32 = widths[c0..c1].iter().sum::<f32>() + gaps;
                if needed <= have {
                    continue;
                }
                let excess = needed - have;
                let basis: f32 = max_basis(&widths[c0..c1]);
                for width in &mut widths[c0..c1] {
                    *width += if basis > 0.0 {
                        excess * *width / basis
                    } else {
                        excess / (c1 - c0) as f32
                    };
                }
            }
            for c in c0..c1 {
                max[c] = max[c].max(min[c]);
            }
        }

        let parent_width = inputs.parent_size.width;
        let padding = self
            .style
            .padding
            .resolve_or_zero(parent_width, resolve_calc_value);
        let border = self
            .style
            .border
            .resolve_or_zero(parent_width, resolve_calc_value);
        let outer = padding.left + padding.right + border.left + border.right;
        let extras = outer + gap * (n - 1) as f32;
        let sum = |v: &[f32]| v.iter().sum::<f32>();
        let (sum_min, sum_max) = (sum(&min), sum(&max));

        let box_sizing_adjustment = if self.style.box_sizing == taffy::BoxSizing::ContentBox {
            outer
        } else {
            0.0
        };
        let resolve = |dimension: taffy::Dimension| {
            dimension
                .maybe_resolve(parent_width, resolve_calc_value)
                .map(|width| width + box_sizing_adjustment)
        };
        let specified = inputs
            .known_dimensions
            .width
            .or_else(|| match inputs.sizing_mode {
                taffy::SizingMode::InherentSize => resolve(self.style.size.width),
                taffy::SizingMode::ContentSize => None,
            });
        let (min_width, max_width) = match inputs.sizing_mode {
            taffy::SizingMode::InherentSize => (
                resolve(self.style.min_size.width.into()),
                resolve(self.style.max_size.width.into()),
            ),
            taffy::SizingMode::ContentSize => (None, None),
        };
        // The width the columns share: what the table's width leaves, or for
        // an auto width what the content wants, within the space there is.
        let mut content = match specified {
            Some(width) => width - extras,
            None => match inputs.available_space.width {
                AvailableSpace::MinContent => sum_min,
                AvailableSpace::MaxContent => sum_max,
                AvailableSpace::Definite(available) => (available - extras).min(sum_max),
            },
        };
        if let Some(max_width) = max_width {
            content = content.min(max_width - extras);
        }
        if let Some(min_width) = min_width {
            content = content.max(min_width - extras);
        }
        // A table is never narrower than its columns' minimum widths
        let content = content.max(sum_min);

        // Successive guesses: every column at its minimum, then percentage
        // columns at their share, then columns with a width at that width,
        // then every column at its maximum.
        let percent = |c: usize, fallback: f32| match kind[c] {
            ColumnKind::Percent(p) => (p * content).max(min[c]),
            _ => fallback,
        };
        let guess_percent: Vec<f32> = (0..n).map(|c| percent(c, min[c])).collect();
        let guess_fixed: Vec<f32> = (0..n)
            .map(|c| match kind[c] {
                ColumnKind::Fixed => max[c],
                _ => guess_percent[c],
            })
            .collect();
        let guess_max: Vec<f32> = (0..n).map(|c| percent(c, max[c])).collect();
        let guesses = [&min, &guess_percent, &guess_fixed, &guess_max];

        let mut widths = guess_max.clone();
        let total_max = sum(&guess_max);
        if content <= sum_min {
            widths = min.clone();
        } else if content < total_max {
            for pair in guesses.windows(2) {
                let (low, high) = (sum(pair[0]), sum(pair[1]));
                if content <= high && high > low {
                    let t = ((content - low) / (high - low)).clamp(0.0, 1.0);
                    widths = (0..n)
                        .map(|c| pair[0][c] + (pair[1][c] - pair[0][c]) * t)
                        .collect();
                    break;
                }
            }
        } else if content > total_max {
            // Free space goes to the auto columns in proportion to their
            // max-content widths, else to the columns with a width, else to
            // the percentage columns.
            let excess = content - total_max;
            let share = |pick: &dyn Fn(usize) -> bool, weights: &[f32], widths: &mut Vec<f32>| {
                let picked: Vec<usize> = (0..n).filter(|&c| pick(c)).collect();
                if picked.is_empty() {
                    return false;
                }
                let basis: f32 = picked.iter().map(|&c| weights[c]).sum();
                for &c in &picked {
                    widths[c] += if basis > 0.0 {
                        excess * weights[c] / basis
                    } else {
                        excess / picked.len() as f32
                    };
                }
                true
            };
            let percents: Vec<f32> = (0..n)
                .map(|c| match kind[c] {
                    ColumnKind::Percent(p) => p,
                    _ => 0.0,
                })
                .collect();
            let _ = share(&|c| kind[c] == ColumnKind::Auto, &max, &mut widths)
                || share(&|c| kind[c] == ColumnKind::Fixed, &max, &mut widths)
                || share(&|_| true, &percents, &mut widths);
        }

        let mut style = self.style.clone();
        style.grid_template_columns = widths
            .iter()
            .map(|&width| {
                let track: TrackSizingFunction = style_helpers::length(width.max(0.0));
                track.into()
            })
            .collect();
        // A specified width smaller than the columns need does not hold.
        if specified.is_some() {
            let needed = sum(&widths) + extras - box_sizing_adjustment;
            style.min_size.width = style_helpers::length(needed);
        }
        Some(style)
    }

    /// Krate patch: gives the rows and row groups a box. They are not laid
    /// out themselves (the cells are the grid items); a row covers its cells
    /// from the first column to the last, a row group covers its rows.
    pub(crate) fn set_row_boxes(&self, doc: &mut LayoutPassState<'_>) {
        if self.cells.is_empty() {
            return;
        }
        let mut x = (f32::INFINITY, f32::NEG_INFINITY);
        let mut row_y = vec![(f32::INFINITY, f32::NEG_INFINITY); self.rows.len()];
        for cell in &self.cells {
            let layout = doc.nodes[cell.node_id].unrounded_layout();
            x = (
                x.0.min(layout.location.x),
                x.1.max(layout.location.x + layout.size.width),
            );
            let first = cell.row as usize;
            let last = (first + cell.rowspan as usize).min(self.rows.len());
            let (top, bottom) = (layout.location.y, layout.location.y + layout.size.height);
            // A cell that spans rows only tells where its first row starts
            // and where its last row ends.
            if let Some(y) = row_y.get_mut(first) {
                y.0 = y.0.min(top);
                if cell.rowspan == 1 {
                    y.1 = y.1.max(bottom);
                }
            }
            if cell.rowspan > 1 && last > first {
                row_y[last - 1].1 = row_y[last - 1].1.max(bottom);
            }
        }
        let mut groups: Vec<(NodeId, f32, f32)> = Vec::new();
        for (row, &(top, bottom)) in self.rows.iter().zip(&row_y) {
            // Krate patch: the row's place would replace that of the box.
            if row.anonymous || !top.is_finite() || !bottom.is_finite() {
                continue;
            }
            doc.mark_unrounded(row.node_id);
            let layout = doc.nodes[row.node_id].unrounded_layout_mut();
            layout.location = taffy::Point { x: x.0, y: top };
            layout.size = taffy::Size {
                width: x.1 - x.0,
                height: (bottom - top).max(0.0),
            };
            if let Some(group) = row.group {
                match groups.iter_mut().find(|(id, _, _)| *id == group) {
                    Some(entry) => {
                        entry.1 = entry.1.min(top);
                        entry.2 = entry.2.max(bottom);
                    }
                    None => groups.push((group, top, bottom)),
                }
            }
        }
        for (group, top, bottom) in groups {
            doc.mark_unrounded(group);
            let layout = doc.nodes[group].unrounded_layout_mut();
            layout.location = taffy::Point { x: x.0, y: top };
            layout.size = taffy::Size {
                width: x.1 - x.0,
                height: (bottom - top).max(0.0),
            };
        }
        // Columns have a box too, over all the rows: scripts measure them.
        let rows = row_y.iter().filter(|y| y.0.is_finite() && y.1.is_finite());
        let (top, bottom) = rows.fold((f32::INFINITY, f32::NEG_INFINITY), |all, y| {
            (all.0.min(y.0), all.1.max(y.1))
        });
        let info = self.computed_grid_info.borrow();
        let Some(tracks) = info.as_ref().map(|i| &i.columns) else {
            return;
        };
        if !top.is_finite() || !bottom.is_finite() {
            return;
        }
        let mut boxes: Vec<(NodeId, f32, f32)> = Vec::new();
        for (column, track) in self.columns.iter().zip(&tracks.positions) {
            for id in [Some(column.node_id), column.group].into_iter().flatten() {
                match boxes.iter_mut().find(|b| b.0 == id) {
                    Some(found) => found.2 = track.end,
                    None => boxes.push((id, track.start, track.end)),
                }
            }
        }
        for (id, left, right) in boxes {
            doc.mark_unrounded(id);
            let layout = doc.nodes[id].unrounded_layout_mut();
            layout.location = taffy::Point { x: left, y: top };
            layout.size = taffy::Size {
                width: (right - left).max(0.0),
                height: (bottom - top).max(0.0),
            };
        }
    }
}

/// The sum of `widths`, as the basis for sharing more width among them.
fn max_basis(widths: &[f32]) -> f32 {
    widths.iter().sum()
}

/// The caption's own margin on its outward side (away from the table grid)
/// or its inward side.
fn own_margin_side(is_bottom: bool, margin: taffy::Rect<f32>, outward: bool) -> f32 {
    match (is_bottom, outward) {
        (false, true) | (true, false) => margin.top,
        (false, false) | (true, true) => margin.bottom,
    }
}
