use super::{Node, TextBrush};
use crate::{BaseDocument, NodeId};
use kurbo::Affine;
use parley::Line;

/// Parley measures along the inline axis. A sideways-lr line starts at the
/// bottom. In vertical-lr the columns progress to the right, but Latin text
/// still runs downwards, so turn each line within its own block extent.
#[derive(Clone, Copy)]
pub struct Columns {
    mode: style::logical_geometry::WritingMode,
    width: f64,
    height: f64,
    block_offset: f64,
}

impl Columns {
    pub fn for_root(doc: &BaseDocument, id: NodeId, scale: f64) -> Option<Self> {
        Self::for_node(doc.get_node(id)?, scale)
    }

    pub(crate) fn for_node(node: &Node, scale: f64) -> Option<Self> {
        let mode = node.primary_styles()?.writing_mode;
        if !mode.is_vertical() {
            return None;
        }
        let layout = node.final_layout();
        let inline = node.element_data()?.inline_layout_data.as_ref()?;
        Some(Self {
            mode,
            width: f64::from(layout.content_box_width()) * scale,
            height: f64::from(layout.content_box_height()) * scale,
            block_offset: f64::from(inline.block_offset) * scale,
        })
    }

    pub fn transform(self, line: &Line<'_, TextBrush>) -> Affine {
        let m = line.metrics();
        self.for_band(f64::from(m.block_min_coord), f64::from(m.block_max_coord))
    }

    /// Map a caret or line band from Parley to physical coordinates.
    pub fn for_band(self, start: f64, end: f64) -> Affine {
        use style::logical_geometry::WritingMode;
        let offset = self.block_offset;
        // The supplied transform already accounts for the block offset in Y.
        if self.mode.contains(WritingMode::WRITING_MODE_SIDEWAYS_LR) {
            Affine::new([0.0, -1.0, 1.0, 0.0, offset, self.height - offset])
        } else {
            let right = if self.mode.is_vertical_lr() {
                start + end + offset
            } else {
                self.width - offset
            };
            Affine::new([0.0, 1.0, -1.0, 0.0, right, -offset])
        }
    }

    /// From physical coordinates relative to the text origin (including
    /// the block offset in Y) to the advance and column used by Parley.
    /// It only needs the block coordinate to identify the column.
    pub fn logical_point(self, x: f64, y: f64) -> (f64, f64) {
        let offset = self.block_offset;
        if self.mode.contains(style::logical_geometry::WritingMode::WRITING_MODE_SIDEWAYS_LR) {
            (self.height - y - offset, x - offset)
        } else if self.mode.is_vertical_lr() {
            (y + offset, x - offset)
        } else {
            (y + offset, self.width - x - offset)
        }
    }
}
