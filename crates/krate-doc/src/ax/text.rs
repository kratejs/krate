//! Text as it is laid out: which part of a paragraph a text node became, where
//! its lines are, and where in them each character is.

use blitz_dom::node::TextBrush;
use blitz_dom::{BaseDocument, NodeId};
use parley::{Layout, PositionedLayoutItem};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// Joins the edges of boxes to their text, see the engine's `strut`.
const JOINER: char = '\u{2060}';
/// Where an inline box is.
const BOX: char = '\u{fffc}';

/// The part of a text on one line.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Bytes of the text.
    pub range: Range<usize>,
    /// From the corner of its element, in pixels of the page.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Bytes of each character, and where it is in the run.
    pub chars: Vec<u8>,
    pub places: Vec<f32>,
    pub widths: Vec<f32>,
    /// The characters words start at.
    pub words: Vec<u16>,
    pub rtl: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub runs: Vec<Run>,
    /// What is selected: from where to where, in bytes, or where the caret is.
    pub selection: Option<(usize, usize)>,
}

struct Cluster {
    range: Range<usize>,
    x: f32,
    width: f32,
    word: bool,
    rtl: bool,
}

struct Line {
    top: f32,
    height: f32,
    /// In the order of the text.
    clusters: Vec<Cluster>,
}

type Lines = Rc<Vec<Line>>;
type Places = Rc<HashMap<NodeId, Range<usize>>>;

/// The layouts that were looked at while the document does not change.
#[derive(Default)]
pub struct Layouts {
    places: RefCell<HashMap<NodeId, Places>>,
    lines: RefCell<HashMap<NodeId, Lines>>,
    /// What is selected, by the element that lays it out.
    selected: OnceCell<Vec<(NodeId, usize, usize)>>,
}

/// A text node in the layout it is part of.
pub struct Placed<'a> {
    pub root: NodeId,
    pub range: Range<usize>,
    text: &'a str,
    layout: &'a Layout<TextBrush>,
    offset: f32,
}

fn lines_of(layout: &Layout<TextBrush>) -> Vec<Line> {
    let scale = layout.scale().max(0.01);
    let mut out = Vec::with_capacity(layout.len());
    for line in layout.lines() {
        let m = line.metrics();
        let mut clusters = Vec::new();
        let mut last = None;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(part) = item else {
                continue;
            };
            let run = part.run();
            // A run with several styles comes once for each.
            if last.replace(run.index()) == Some(run.index()) {
                continue;
            }
            let mut x = part.offset();
            for c in run.visual_clusters() {
                let width = c.advance();
                clusters.push(Cluster {
                    range: c.text_range(),
                    x: x / scale,
                    width: width / scale,
                    word: c.is_word_boundary() && !c.is_space_or_nbsp(),
                    rtl: c.is_rtl(),
                });
                x += width;
            }
        }
        clusters.sort_by_key(|c| c.range.start);
        out.push(Line {
            top: m.block_min_coord / scale,
            height: (m.block_max_coord - m.block_min_coord) / scale,
            clusters,
        });
    }
    out
}

/// The runs of a part of a layout, and the text without what stands for boxes.
fn runs_in(text: &str, lines: &[Line], part: &Range<usize>, at: (f32, f32)) -> Text {
    let mut out = Text::default();
    for line in lines {
        let from = line
            .clusters
            .partition_point(|c| c.range.start < part.start);
        let inside = line.clusters[from..]
            .iter()
            .take_while(|c| c.range.start < part.end);
        let start = out.text.len();
        let (mut chars, mut found) = (Vec::new(), Vec::<&Cluster>::new());
        for c in inside {
            let Some(piece) = text.get(c.range.clone()) else {
                continue;
            };
            if piece.is_empty() || piece.chars().all(|c| c == JOINER || c == BOX) {
                continue;
            }
            // One character is selected at once, even one with several marks.
            let Ok(len) = u8::try_from(piece.len()) else {
                continue;
            };
            out.text.push_str(piece);
            chars.push(len);
            found.push(c);
        }
        if found.is_empty() {
            continue;
        }
        let left = found.iter().map(|c| c.x).fold(f32::INFINITY, f32::min);
        let right = found.iter().map(|c| c.x + c.width).fold(left, f32::max);
        let rtl = found[0].rtl;
        let place = |c: &&Cluster| {
            if rtl {
                right - c.x - c.width
            } else {
                c.x - left
            }
        };
        out.runs.push(Run {
            range: start..out.text.len(),
            x: at.0 + left,
            y: at.1 + line.top,
            width: right - left,
            height: line.height,
            places: found.iter().map(place).collect(),
            widths: found.iter().map(|c| c.width).collect(),
            words: (0..found.len())
                .filter(|i| found[*i].word)
                .filter_map(|i| u16::try_from(i).ok())
                .collect(),
            chars,
            rtl,
        });
    }
    out
}

impl Layouts {
    /// Where a text node is laid out. `None` when nothing of it is.
    pub fn place<'a>(&self, doc: &'a BaseDocument, node: NodeId) -> Option<Placed<'a>> {
        let root = doc.get_node(node)?.inline_root_ancestor().or_else(|| {
            let parent = doc.get_node(doc.get_node(node)?.parent?)?;
            parent.inline_root_ancestor()
        })?;
        let inline = root.element_data()?.inline_layout_data.as_ref()?;
        let places = self.places.borrow().get(&root.id).cloned();
        let places = places.unwrap_or_else(|| {
            let end = inline.text.len();
            let mut all = HashMap::with_capacity(inline.sources.len());
            for (i, (from, node)) in inline.sources.iter().enumerate() {
                let to = inline
                    .sources
                    .get(i + 1)
                    .map_or(end, |(next, _)| *next as usize);
                let to = to.min(end);
                all.insert(*node, (*from as usize).min(to)..to);
            }
            let all = Rc::new(all);
            self.places.borrow_mut().insert(root.id, all.clone());
            all
        });
        let range = places.get(&node).filter(|r| !r.is_empty())?.clone();
        Some(Placed {
            root: root.id,
            range,
            text: &inline.text,
            layout: &inline.layout,
            offset: inline.block_offset,
        })
    }

    /// The text of a node as it is shown.
    pub fn text(&self, doc: &BaseDocument, node: NodeId) -> Option<String> {
        let placed = self.place(doc, node)?;
        let text = placed.text.get(placed.range)?;
        let text: String = text.chars().filter(|c| *c != JOINER && *c != BOX).collect();
        (!text.is_empty()).then_some(text)
    }

    /// The text with its lines, whose places are from the corner of the element
    /// that lays it out.
    pub fn laid_out(&self, doc: &BaseDocument, node: NodeId) -> Option<(NodeId, Text)> {
        let placed = self.place(doc, node)?;
        let lines = self.lines.borrow().get(&placed.root).cloned();
        let lines = lines.unwrap_or_else(|| {
            let lines = Rc::new(lines_of(placed.layout));
            self.lines.borrow_mut().insert(placed.root, lines.clone());
            lines
        });
        let l = doc.get_node(placed.root)?.unrounded_layout();
        let at = (
            l.padding.left + l.border.left,
            l.padding.top + l.border.top + placed.offset,
        );
        let mut text = runs_in(placed.text, &lines, &placed.range, at);
        text.selection = self.selected(doc, &placed);
        (!text.runs.is_empty()).then_some((placed.root, text))
    }

    fn selected(&self, doc: &BaseDocument, placed: &Placed<'_>) -> Option<(usize, usize)> {
        let ranges = self
            .selected
            .get_or_init(|| doc.get_text_selection_ranges());
        let (_, from, to) = ranges.iter().find(|(root, ..)| *root == placed.root)?;
        let from = (*from).max(placed.range.start);
        let to = (*to).min(placed.range.end);
        (from < to).then(|| (shown_before(placed, from), shown_before(placed, to)))
    }
}

/// How many bytes of the shown text are before a place in the layout.
fn shown_before(placed: &Placed<'_>, at: usize) -> usize {
    let text = placed.text.get(placed.range.start..at).unwrap_or_default();
    let shown = text.chars().filter(|c| *c != JOINER && *c != BOX);
    shown.map(char::len_utf8).sum()
}

/// The byte of a layout that is at a byte of the shown text of a node: what
/// [`Layouts::laid_out`] did, backwards.
pub fn layout_offset(placed: &Placed<'_>, shown: usize) -> usize {
    let mut left = shown;
    let part = placed.text.get(placed.range.clone()).unwrap_or_default();
    for (at, c) in part.char_indices() {
        if c == JOINER || c == BOX {
            continue;
        }
        if left == 0 {
            return placed.range.start + at;
        }
        left = left.saturating_sub(c.len_utf8());
    }
    placed.range.end
}

/// The text of a field with its lines and its caret. The places are from the
/// corner of the field.
pub fn of_field(doc: &BaseDocument, field: NodeId, secret: bool) -> Option<Text> {
    let node = doc.get_node(field)?;
    let input = node.element_data()?.text_input_data()?;
    let editor = &input.editor;
    let (text, selection) = (editor.raw_text(), editor.raw_selection());
    let selection = Some((selection.anchor().index(), selection.focus().index()));
    let l = node.unrounded_layout();
    let mut at = (l.padding.left + l.border.left, l.padding.top + l.border.top);
    let line = l.content_box_height();
    let mut out = match editor.try_layout() {
        Some(layout) => {
            at.1 += node.text_input_v_centering_offset(f64::from(layout.scale())) as f32;
            if input.is_multiline {
                at.1 -= input.scroll_offset;
            } else {
                at.0 -= input.scroll_offset;
            }
            runs_in(text, &lines_of(layout), &(0..text.len()), at)
        }
        None => Text::default(),
    };
    // A break at the end has a line after it, and an empty field still has a
    // place for the caret.
    if out.runs.is_empty() || (input.is_multiline && text.ends_with('\n')) {
        let below = out.runs.last().map(|r| (r.y + r.height, r.height));
        let (y, height) = below.unwrap_or((at.1, line));
        out.runs.push(Run {
            range: out.text.len()..out.text.len(),
            x: at.0,
            y,
            width: 0.0,
            height,
            chars: Vec::new(),
            places: Vec::new(),
            widths: Vec::new(),
            words: Vec::new(),
            rtl: false,
        });
    }
    if out.text == text {
        out.selection = selection;
    }
    if secret {
        hide(&mut out);
    }
    Some(out)
}

/// Shows a password as dots, one for each character.
fn hide(text: &mut Text) {
    const DOT: &str = "\u{2022}";
    let count = |to: usize| text.text.get(..to).map_or(0, |t| t.chars().count()) * DOT.len();
    let selection = text.selection.map(|(a, b)| (count(a), count(b)));
    let all = text.text.chars().count();
    if let Some(run) = text.runs.first_mut() {
        let each = run.width / all.max(1) as f32;
        run.chars = vec![DOT.len() as u8; all];
        run.places = (0..all).map(|i| i as f32 * each).collect();
        run.widths = vec![each; all];
        run.words = Vec::new();
        run.range = 0..all * DOT.len();
    }
    text.runs.truncate(1);
    text.text = DOT.repeat(all);
    text.selection = selection;
}
