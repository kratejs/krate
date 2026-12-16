//! TSX/TS/JS frontend built on oxc_parser, oxc_semantic, and oxc_resolver.
//!
//! Stage 1 wires oxc_allocator + oxc_parser + oxc_semantic + oxc_resolver here
//! so downstream crates (krate-ir, krate-tools) consume an open, arena-backed AST.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Tsx,
    Ts,
    Jsx,
    Js,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedModule {
    pub path: PathBuf,
    pub kind: SourceKind,
    pub source_len: usize,
}

pub fn classify_source(path: &std::path::Path) -> Option<SourceKind> {
    match path.extension().and_then(|e| e.to_str()) {
        Some("tsx") => Some(SourceKind::Tsx),
        Some("ts") | Some("mts") | Some("cts") => Some(SourceKind::Ts),
        Some("jsx") => Some(SourceKind::Jsx),
        Some("js") | Some("mjs") | Some("cjs") => Some(SourceKind::Js),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn classifies_supported_extensions() {
        assert_eq!(
            classify_source(Path::new("index.tsx")),
            Some(SourceKind::Tsx)
        );
        assert_eq!(classify_source(Path::new("mod.mjs")), Some(SourceKind::Js));
        assert_eq!(classify_source(Path::new("styles.css")), None);
    }
}
