//! [scriptc](https://scriptc.dev), which compiles TypeScript to a program: what
//! Krate needs installed for it, and what it says about code.

use std::path::Path;

use serde::Deserialize;

use crate::toolrun::program;

/// What is missing to link programs for this machine, and what to do: scriptc
/// calls clang, or zig on Windows and for other systems.
pub fn missing_linker(cross: bool) -> Option<(&'static str, String)> {
    let linker = if cross || cfg!(windows) {
        "zig"
    } else {
        "clang"
    };
    let given = std::env::var_os("SCRIPTC_LINKER").is_some_and(|v| !v.is_empty());
    (!given && program(linker).is_none())
        .then(|| (linker, format!("install {linker}, or set SCRIPTC_LINKER")))
}

pub const INSTALL: &str = "install it with npm install -g scriptc (needs Node 24 or later)";

/// The document of `--print=diagnostics`.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Document {
    schema: String,
    schema_version: u32,
    pub success: bool,
    pub diagnostics: Vec<Remark>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Remark {
    pub code: String,
    pub severity: String,
    pub scope: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub message: String,
    pub hint: String,
}

impl Remark {
    /// Whether it is about code that the program reaches.
    pub fn counts(&self) -> bool {
        ["reached", "preflight", ""].contains(&&*self.scope)
    }
}

/// Reads what `scriptc coverage` printed.
pub fn document(said: &str) -> Result<Document, String> {
    // Lines about its progress may stand around it.
    let start = said.find("{\"schema\"").or_else(|| said.find('{'));
    let json = match (start, said.rfind('}')) {
        (Some(start), Some(end)) if start < end => &said[start..=end],
        _ => said,
    };
    let document: Document =
        serde_json::from_str(json).map_err(|e| format!("reading its diagnostics: {e}"))?;
    if document.schema != "scriptc-diagnostics" {
        return Err(format!("unexpected output (schema {:?})", document.schema));
    }
    if document.schema_version != 1 {
        let version = document.schema_version;
        return Err(format!(
            "version {version} of its diagnostics is newer than this Krate understands (1)"
        ));
    }
    Ok(document)
}

/// The line of a file, for the caret of a diagnostic.
pub fn source_line(file: &Path, line: u32) -> String {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let line = text.lines().nth(line.saturating_sub(1) as usize);
    line.unwrap_or_default().to_owned()
}
