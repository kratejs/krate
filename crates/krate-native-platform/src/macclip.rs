//! The names of the formats on the clipboard of macOS.

use crate::clipboard::{FILES, HTML, PNG, RTF, TEXT};

const NAMES: [(&str, &str); 5] = [
    (TEXT, "public.utf8-plain-text"),
    (HTML, "public.html"),
    (RTF, "public.rtf"),
    (PNG, "public.png"),
    (FILES, "public.file-url"),
];

/// The type identifier of a format. One without keeps its own name.
pub(crate) fn type_name(mime: &str) -> &str {
    NAMES
        .iter()
        .find(|(m, _)| *m == mime)
        .map_or(mime, |(_, name)| name)
}

/// The formats a list of types stands for, each once. The system adds the
/// names that types had before identifiers, which say nothing new.
pub(crate) fn formats(types: &[String]) -> Vec<String> {
    let old = ["NS", "NeXT", "Apple ", "CorePasteboard", "Unicode", "dyn."];
    let mut out: Vec<String> = Vec::new();
    for t in types {
        if old.iter().any(|prefix| t.starts_with(prefix)) {
            continue;
        }
        let name = NAMES
            .iter()
            .find(|(_, name)| name == t)
            .map_or(t.as_str(), |(mime, _)| mime);
        let name = if t == "public.plain-text" || t == "public.utf16-external-plain-text" {
            TEXT
        } else {
            name
        };
        if !out.iter().any(|f| f == name) {
            out.push(name.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_become_formats_once() {
        let types = [
            "public.utf8-plain-text",
            "NSStringPboardType",
            "public.html",
            "Apple HTML pasteboard type",
            "public.plain-text",
            "application/x-krate",
        ];
        let types = types.map(str::to_owned);
        assert_eq!(formats(&types), [TEXT, HTML, "application/x-krate"]);
        assert_eq!(type_name(PNG), "public.png");
        assert_eq!(type_name("a/b"), "a/b");
    }
}
