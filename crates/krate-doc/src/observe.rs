//! What the observers of sizes and of intersections ask with every frame, for
//! all of their targets at once: which of them changed. A page has hundreds,
//! and a frame in which it only scrolls changes few or none.

use crate::dom::{connected, is_element, undisplayed};
use blitz_dom::{BaseDocument as Doc, NodeId};
use std::collections::HashMap;
use style::properties::ComputedValues;
use style::values::computed::Overflow;

/// Left, top, right and bottom in the viewport.
pub type Edges = [f64; 4];

/// What the boxes around a node leave of what is in it.
#[derive(Clone, Copy)]
enum Around {
    /// It or an element around it is `display: none`.
    Hidden,
    /// It is not in the element that is the root of the observer.
    Outside,
    Clip(Edges),
}

const ALL: Edges = [
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
    f64::INFINITY,
    f64::INFINITY,
];

fn cut(a: Edges, b: Edges) -> Edges {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

/// The clips around targets of one frame: those of one list have their
/// ancestors in common.
struct Clips {
    known: HashMap<NodeId, Around>,
    /// The root of the observer, if it is an element. What it clips itself is in
    /// the edges the observer looks at, with its margin.
    within: Option<NodeId>,
}

impl Clips {
    /// What the elements from `at` upwards leave.
    fn around(&mut self, doc: &Doc, at: Option<NodeId>) -> Around {
        let root = doc.try_root_element().map(|n| n.id);
        let mut way = Vec::new();
        let mut at = at;
        let mut found = match self.within {
            Some(_) => Around::Outside,
            None => Around::Clip(ALL),
        };
        while let Some(id) = at.filter(|id| is_element(doc, *id)) {
            if let Some(known) = self.known.get(&id) {
                found = *known;
                break;
            }
            way.push(id);
            at = doc.get_node(id).and_then(|n| n.parent);
        }
        for id in way.into_iter().rev() {
            found = match found {
                Around::Hidden => found,
                _ if undisplayed(doc, id) => Around::Hidden,
                _ if Some(id) == self.within => Around::Clip(ALL),
                Around::Clip(edges) if Some(id) != root => Around::Clip(cut(edges, own(doc, id))),
                _ => found,
            };
            self.known.insert(id, found);
        }
        found
    }

    /// The box of a target, zeros when it is not rendered, and the part of it that
    /// shows, if it is not scrolled out of a box around it.
    fn seen(&mut self, doc: &Doc, id: NodeId) -> (Edges, Option<Edges>) {
        if !connected(doc, id) || undisplayed(doc, id) {
            return ([0.0; 4], None);
        }
        let parent = doc.get_node(id).and_then(|n| n.parent);
        let around = self.around(doc, parent);
        if matches!(around, Around::Hidden) {
            return ([0.0; 4], None);
        }
        let r = doc.get_transformed_bounding_rect(id);
        let box_ = r.map_or([0.0; 4], |r| [r.x, r.y, r.x + r.width, r.y + r.height]);
        let Around::Clip(clip) = around else {
            return (box_, None);
        };
        let seen = cut(box_, clip);
        let shows = seen[2] >= seen[0] && seen[3] >= seen[1];
        (box_, shows.then_some(seen))
    }
}

/// What the overflow of an element leaves of its content.
fn own(doc: &Doc, id: NodeId) -> Edges {
    let clips = |style: &ComputedValues| {
        let style = style.get_box();
        (
            style.overflow_x != Overflow::Visible,
            style.overflow_y != Overflow::Visible,
        )
    };
    let (x, y) = doc.with_computed_style(id, clips).unwrap_or_default();
    let mut edges = ALL;
    if !x && !y {
        return edges;
    }
    if let (Some(node), Some(b)) = (doc.get_node(id), doc.get_client_bounding_rect(id)) {
        let border = node.final_layout().border;
        if x {
            edges[0] = b.x + f64::from(border.left);
            edges[2] = b.x + b.width - f64::from(border.right);
        }
        if y {
            edges[1] = b.y + f64::from(border.top);
            edges[3] = b.y + b.height - f64::from(border.bottom);
        }
    }
    edges
}

/// The threshold a target is past and whether it intersects, as
/// `IntersectionObserver` counts them (`deliverIntersections`).
fn crossing(seen: Option<Edges>, box_: Edges, root: Edges, thresholds: &[f64]) -> (i32, bool) {
    let Some(seen) = seen else {
        return (-1, false);
    };
    let shows = cut(seen, root);
    if shows[2] < shows[0] || shows[3] < shows[1] {
        return (-1, false);
    }
    let area = (box_[2] - box_[0]) * (box_[3] - box_[1]);
    let ratio = if area > 0.0 {
        (shows[2] - shows[0]) * (shows[3] - shows[1]) / area
    } else {
        1.0
    };
    let past = thresholds.iter().rposition(|t| ratio >= *t);
    let intersects = thresholds.first().is_some_and(|t| *t == 0.0 || ratio >= *t);
    (past.map_or(0, |i| i as i32 + 1), intersects)
}

/// Of each target whose crossing is not the one in `known` (two numbers each: the
/// threshold, and whether it intersects) nine numbers: its place in `targets`, its
/// box, and the part of it that shows, NaN for none. `within` is the root of the
/// observer if that is an element, `root` its edges with the margin.
pub fn crossed(
    doc: &Doc,
    targets: impl Iterator<Item = NodeId>,
    known: &[i32],
    within: Option<NodeId>,
    root: Edges,
    thresholds: &[f64],
) -> Vec<f64> {
    let mut out = Vec::new();
    let mut clips = Clips {
        known: HashMap::new(),
        within,
    };
    for (i, (id, known)) in targets.zip(known.as_chunks::<2>().0).enumerate() {
        let (r, seen) = clips.seen(doc, id);
        let (past, intersects) = crossing(seen, r, root, thresholds);
        if *known != [past, i32::from(intersects)] {
            out.push(i as f64);
            out.extend(r);
            out.extend(seen.unwrap_or([f64::NAN; 4]));
        }
    }
    out
}

/// Width and height of the content box and of the border box, and where the
/// content starts. Zeros for what is not displayed.
pub fn sizes(doc: &Doc, id: NodeId) -> [f64; 6] {
    Shown::default().sizes(doc, id)
}

/// Whether elements are displayed, as far as one frame asked: a hidden box keeps
/// the layout it had.
#[derive(Default)]
struct Shown(HashMap<NodeId, bool>);

impl Shown {
    fn is(&mut self, doc: &Doc, id: NodeId) -> bool {
        let mut way = Vec::new();
        let mut at = Some(id);
        let mut shown = true;
        while let Some(id) = at.filter(|id| is_element(doc, *id)) {
            if let Some(known) = self.0.get(&id) {
                shown = *known;
                break;
            }
            way.push(id);
            if undisplayed(doc, id) {
                shown = false;
                break;
            }
            at = doc.get_node(id).and_then(|n| n.parent);
        }
        // What is above a hidden element was not looked at.
        self.0.extend(way.into_iter().map(|id| (id, shown)));
        shown
    }

    fn sizes(&mut self, doc: &Doc, id: NodeId) -> [f64; 6] {
        match doc.get_node(id) {
            Some(node) if self.is(doc, id) => sizes_of(node),
            _ => [0.0; 6],
        }
    }
}

fn sizes_of(node: &blitz_dom::Node) -> [f64; 6] {
    let l = node.final_layout();
    let across = l.border.left + l.border.right + l.scrollbar_size.width;
    let down = l.border.top + l.border.bottom + l.scrollbar_size.height;
    let width = l.size.width - across - l.padding.left - l.padding.right;
    let height = l.size.height - down - l.padding.top - l.padding.bottom;
    [
        width.max(0.0),
        height.max(0.0),
        l.size.width,
        l.size.height,
        l.padding.left,
        l.padding.top,
    ]
    .map(f64::from)
}

/// The places in `targets` of those whose size is not the one in `known`
/// (three numbers each: 1 for the border box, width and height).
pub fn resized(doc: &Doc, targets: impl Iterator<Item = NodeId>, known: &[f64]) -> Vec<f64> {
    let mut out = Vec::new();
    let mut shown = Shown::default();
    for (i, (id, [border, w, h])) in targets.zip(known.as_chunks::<3>().0).enumerate() {
        let s = shown.sizes(doc, id);
        let now = if *border == 1.0 {
            [s[2], s[3]]
        } else {
            [s[0], s[1]]
        };
        if now != [*w, *h] {
            out.push(i as f64);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_count_as_in_the_script() {
        let of = |seen: Edges, thresholds: &[f64]| {
            crossing(
                Some(seen),
                [0.0, 0.0, 10.0, 10.0],
                [0.0, 0.0, 100.0, 5.0],
                thresholds,
            )
        };
        let whole = [0.0, 0.0, 10.0, 10.0];
        assert_eq!(of(whole, &[0.0]), (1, true));
        assert_eq!(of(whole, &[0.25, 0.5, 1.0]), (2, true));
        assert_eq!(of(whole, &[0.75]), (0, false));
        assert_eq!(of([0.0, 5.0, 10.0, 10.0], &[0.0]), (1, true), "edges touch");
        assert_eq!(of([0.0, 6.0, 10.0, 10.0], &[0.0]), (-1, false));
        assert_eq!(crossing(None, whole, whole, &[0.0]), (-1, false));
        let line = [3.0, 3.0, 3.0, 9.0];
        assert_eq!(
            crossing(Some(line), line, whole, &[1.0]),
            (1, true),
            "no area"
        );
    }
}
