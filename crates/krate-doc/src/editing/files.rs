//! The files the user gives an `input` of type `file`: chosen in a dialog, or
//! dropped on it.

use super::transfer::{FileItem, Item, Mode, Transfer};
use super::{state, state_mut};
use crate::dom::{attribute, tag};
use blitz_dom::{BaseDocument, NodeId};
use std::path::PathBuf;

/// What one input holds, and how often that has changed.
#[derive(Debug)]
pub(crate) struct Given {
    node: NodeId,
    pub(crate) files: Transfer,
    pub(crate) times: u32,
}

/// Whether files can be given to `node`.
#[must_use]
pub fn takes_files(doc: &BaseDocument, node: NodeId) -> bool {
    doc.get_node(node).is_some()
        && &*tag(doc, node) == "input"
        && attribute(doc, node, "type").is_some_and(|t| t.eq_ignore_ascii_case("file"))
        && attribute(doc, node, "disabled").is_none()
}

/// What the user gave `node`, if they ever did, and how often.
#[must_use]
pub fn of(doc: &BaseDocument, node: NodeId) -> Option<(Transfer, u32)> {
    let g = state(doc)?.files.iter().find(|g| g.node == node)?;
    Some((g.files.clone(), g.times))
}

/// The user gives `node` these files. The events are due after this.
pub(crate) fn give(doc: &mut BaseDocument, node: NodeId, mut files: Vec<FileItem>) {
    if files.is_empty() || !takes_files(doc, node) {
        return;
    }
    if attribute(doc, node, "multiple").is_none() {
        files.truncate(1);
    }
    let files = Transfer::of(files.into_iter().map(Item::File).collect(), Mode::ReadOnly);
    let state = state_mut(doc);
    match state.files.iter_mut().find(|g| g.node == node) {
        Some(g) => {
            g.files = files;
            g.times += 1;
        }
        None => state.files.push(Given {
            node,
            files,
            times: 1,
        }),
    }
    state.given.push(node);
}

/// The same for files that are named.
pub(crate) fn give_paths(doc: &mut BaseDocument, node: NodeId, paths: Vec<PathBuf>) {
    give(doc, node, paths.into_iter().map(FileItem::at).collect());
}

/// Asks for a dialog that chooses files for `node`.
pub fn ask(doc: &mut BaseDocument, node: NodeId) {
    if takes_files(doc, node) {
        state_mut(doc).pick = Some(node);
    }
}

/// The input that wants a dialog.
pub(crate) fn take_asked(doc: &mut BaseDocument) -> Option<NodeId> {
    state(doc).filter(|s| s.pick.is_some())?;
    state_mut(doc).pick.take()
}

/// The inputs that were given files since this was asked last.
pub(crate) fn take_given(doc: &mut BaseDocument) -> Vec<NodeId> {
    if state(doc).is_none_or(|s| s.given.is_empty()) {
        return Vec::new();
    }
    std::mem::take(&mut state_mut(doc).given)
}
