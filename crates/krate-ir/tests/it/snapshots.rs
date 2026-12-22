//! Snapshots of the IR's reactive structure: which regions are dynamic,
//! the cells they read, slot ids, island and runtime boundaries, and the
//! initial render with hydration markers.

use crate::common;

#[test]
fn ir_snapshots() {
    let ctx = common::context();
    for (name, files) in common::IR_CASES {
        let (snap, html) = common::compile_case(&ctx, files);
        insta::assert_snapshot!(*name, format!("{snap}\nhtml:\n{html}\n"));
    }
}
