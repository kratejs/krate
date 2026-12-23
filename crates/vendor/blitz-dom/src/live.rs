//! Krate patch: places in the document that move with it, for the selection and
//! for ranges of scripts, and what `krate-doc` keeps with a document. A document
//! without any pays a comparison for each mutation.

use crate::BaseDocument;
use blitz_traits::node_id::NodeId;

/// A place between two children of a node, or between two UTF-16 units of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub node: NodeId,
    pub offset: usize,
}

/// The places that follow the changes of the document, by the numbers they got.
#[derive(Debug, Default)]
pub struct LivePlaces {
    places: Vec<Option<Place>>,
    free: Vec<usize>,
    /// A change of a text has moved one.
    pushed: bool,
}

impl LivePlaces {
    pub fn add(&mut self, place: Place) -> usize {
        match self.free.pop() {
            Some(at) => {
                self.places[at] = Some(place);
                at
            }
            None => {
                self.places.push(Some(place));
                self.places.len() - 1
            }
        }
    }

    pub fn get(&self, at: usize) -> Option<Place> {
        self.places.get(at).copied().flatten()
    }

    pub fn set(&mut self, at: usize, place: Place) {
        if let Some(Some(old)) = self.places.get_mut(at) {
            *old = place;
        }
    }

    pub fn remove(&mut self, at: usize) {
        if self.places.get_mut(at).is_some_and(|p| p.take().is_some()) {
            self.free.push(at);
        }
    }

    /// A text was cut: what was after the cut is in `node` now, which is the next child of
    /// its parent.
    pub fn split(&mut self, (old, at): (NodeId, usize), node: NodeId, (parent, index): (NodeId, usize)) {
        self.pushed = true;
        for place in self.each() {
            if place.node == old && place.offset > at {
                *place = Place {
                    node,
                    offset: place.offset - at,
                };
            } else if place.node == parent && place.offset == index {
                place.offset += 1;
            }
        }
    }

    /// A text was put behind another, `by` units into it, and goes.
    pub fn merge(&mut self, from: NodeId, into: NodeId, by: usize) {
        self.pushed = true;
        for place in self.each().filter(|p| p.node == from) {
            *place = Place {
                node: into,
                offset: place.offset + by,
            };
        }
    }

    /// The places with their numbers.
    pub fn all(&self) -> impl Iterator<Item = (usize, Place)> + '_ {
        self.places.iter().enumerate().filter_map(|(i, p)| Some((i, (*p)?)))
    }

    /// Whether a change of a text has moved one since this was asked last.
    pub fn take_pushed(&mut self) -> bool {
        std::mem::take(&mut self.pushed)
    }

    pub fn len(&self) -> usize {
        self.places.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn each(&mut self) -> impl Iterator<Item = &mut Place> {
        self.places.iter_mut().flatten()
    }
}

/// What is painted of a selection that `krate-doc` keeps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintedSelection {
    /// The parts by the inline root that lays them out, in bytes of its text.
    pub ranges: Vec<(NodeId, usize, usize)>,
    /// The caret in text that is edited in place: the inline root, the byte, and
    /// whether it belongs to the character before.
    pub caret: Option<(NodeId, usize, bool)>,
}

/// What a document has only once something in it is selected or edited.
#[derive(Default)]
pub struct Living {
    pub places: LivePlaces,
    pub painted: Option<PaintedSelection>,
    /// The state of `krate-doc`.
    pub state: Option<Box<dyn std::any::Any>>,
}

impl BaseDocument {
    pub fn living(&self) -> Option<&Living> {
        self.living.as_deref()
    }

    pub fn living_mut(&mut self) -> &mut Living {
        self.living.get_or_insert_with(Box::default)
    }

    /// Before `node` leaves its parent.
    pub(crate) fn places_leave(&mut self, node: NodeId) {
        let Some(mut living) = self.living.take() else {
            return;
        };
        if !living.places.is_empty()
            && let Some(parent) = self.nodes.get(node).and_then(|n| n.parent)
        {
            let index = self.nodes[parent].index_of_child(node).unwrap_or(0);
            for place in living.places.each() {
                if place.node == parent {
                    if place.offset > index {
                        place.offset -= 1;
                    }
                } else if self.is_inside(place.node, node) {
                    *place = Place {
                        node: parent,
                        offset: index,
                    };
                }
            }
        }
        self.living = Some(living);
    }

    /// After `count` nodes came into `parent` at `index`.
    pub(crate) fn places_come(&mut self, parent: NodeId, index: usize, count: usize) {
        let Some(living) = &mut self.living else {
            return;
        };
        for place in living.places.each() {
            if place.node == parent && place.offset > index {
                place.offset += count;
            }
        }
    }

    /// After `count` units of a text at `offset` became `new` others.
    pub(crate) fn places_replace(&mut self, node: NodeId, offset: usize, count: usize, new: usize) {
        let Some(living) = &mut self.living else {
            return;
        };
        let mut pushed = false;
        for place in living.places.each() {
            if place.node == node && place.offset > offset {
                let old = place.offset;
                place.offset = if place.offset <= offset + count {
                    offset
                } else {
                    place.offset - count + new
                };
                pushed |= place.offset != old;
            }
        }
        living.places.pushed |= pushed;
    }

    /// Before the children of a node go together: what is in them is at its start then.
    pub fn places_empty(&mut self, node: NodeId) {
        let Some(mut living) = self.living.take() else {
            return;
        };
        for place in living.places.each() {
            if self.is_inside(place.node, node) {
                *place = Place { node, offset: 0 };
            }
        }
        self.living = Some(living);
    }

    /// Whether `node` is `ancestor` or in it.
    pub fn is_inside(&self, node: NodeId, ancestor: NodeId) -> bool {
        let mut at = Some(node);
        while let Some(id) = at {
            if id == ancestor {
                return true;
            }
            at = self.nodes.get(id).and_then(|n| n.parent);
        }
        false
    }
}
