use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Tsx,
    Ts,
    Jsx,
    Js,
}

pub fn classify_source(path: &Path) -> Option<SourceKind> {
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
