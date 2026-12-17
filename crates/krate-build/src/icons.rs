//! `<Icon>`: inline SVG (placeholder until the icon stage).

use std::path::Path;

use krate_diag::Diagnostic;

#[derive(Debug)]
pub struct Icons {}

impl Icons {
    pub fn new(_root: &Path) -> Self {
        Icons {}
    }

    pub fn render(
        &self,
        _tag: &krate_ir::ir::Builtin<'_>,
        _file: &str,
    ) -> Result<Option<String>, Box<Diagnostic>> {
        Ok(None)
    }
}
