//! Arena-allocated IR tree, signal/reactivity analysis, static evaluation,
//! and client island boundary lowering.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrNode {
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<IrNode>,
    },
    Text(String),
    DynamicText {
        expr: String,
        slot_id: u32,
    },
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PageIr {
    pub route: String,
    pub root: Vec<IrNode>,
    pub has_signals: bool,
}
