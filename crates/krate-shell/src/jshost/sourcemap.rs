//! Turns positions in the host bundle back into positions in the sources.

use serde::Deserialize;

#[derive(Debug, Clone, Copy)]
struct Segment {
    column: i64,
    /// Source, line and column, zero-based.
    from: Option<(usize, i64, i64)>,
}

/// A version 3 source map without sections.
#[derive(Debug)]
pub struct SourceMap {
    sources: Vec<String>,
    lines: Vec<Vec<Segment>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    version: i64,
    #[serde(default)]
    source_root: Option<String>,
    #[serde(default)]
    sources: Vec<Option<String>>,
    #[serde(default)]
    mappings: String,
}

/// Reads one base64 VLQ number.
fn number(text: &mut impl Iterator<Item = u8>) -> Option<Result<i64, String>> {
    let (mut value, mut shift) = (0i64, 0);
    loop {
        let c = match text.next() {
            Some(c) => c,
            None if shift == 0 => return None,
            None => return Some(Err("truncated mappings".into())),
        };
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Some(Err(format!("bad mappings character {:?}", c as char))),
        };
        value |= i64::from(digit & 31) << shift;
        if digit & 32 == 0 {
            let n = value >> 1;
            return Some(Ok(if value & 1 == 1 { -n } else { n }));
        }
        shift += 5;
        if shift > 30 {
            return Some(Err("mappings value too large".into()));
        }
    }
}

impl SourceMap {
    pub fn parse(json: &[u8]) -> Result<Self, String> {
        let raw: Raw = serde_json::from_slice(json).map_err(|e| format!("source map: {e}"))?;
        if raw.version != 3 {
            return Err(format!("source map: unsupported version {}", raw.version));
        }
        let root = raw.source_root.unwrap_or_default();
        let sources: Vec<String> = raw
            .sources
            .into_iter()
            .map(|s| {
                let s = s.unwrap_or_default();
                if root.is_empty() || s.contains("://") || s.starts_with('/') {
                    s
                } else {
                    format!("{}/{s}", root.trim_end_matches('/'))
                }
            })
            .collect();
        let lines = decode(&raw.mappings, sources.len()).map_err(|e| format!("source map: {e}"))?;
        Ok(Self { sources, lines })
    }

    /// The source position of the nearest mapping at or before a one-based
    /// line and column of the bundle.
    pub fn find(&self, line: usize, column: usize) -> Option<(&str, i64, i64)> {
        let segments = self.lines.get(line.checked_sub(1)?)?;
        let column = i64::try_from(column).ok()? - 1;
        let end = segments.partition_point(|s| s.column <= column);
        let (source, line, column) = segments[..end].iter().rev().find_map(|s| s.from)?;
        Some((&self.sources[source], line + 1, column + 1))
    }
}

fn decode(mappings: &str, sources: usize) -> Result<Vec<Vec<Segment>>, String> {
    let (mut source, mut line, mut column) = (0i64, 0i64, 0i64);
    let mut lines = Vec::new();
    for text in mappings.split(';') {
        let mut at = 0;
        let mut segments = Vec::new();
        for segment in text.split(',').filter(|s| !s.is_empty()) {
            let mut bytes = segment.bytes();
            let mut fields = Vec::with_capacity(5);
            while let Some(n) = number(&mut bytes) {
                fields.push(n?);
            }
            at += fields[0];
            let from = match fields.len() {
                1 => None,
                4 | 5 => {
                    source += fields[1];
                    line += fields[2];
                    column += fields[3];
                    let index = usize::try_from(source).ok().filter(|i| *i < sources);
                    match index {
                        Some(i) if line >= 0 && column >= 0 => Some((i, line, column)),
                        _ => return Err("segment out of range".into()),
                    }
                }
                n => return Err(format!("a segment has {n} fields")),
            };
            segments.push(Segment { column: at, from });
        }
        segments.sort_by_key(|s| s.column);
        lines.push(segments);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_mapping_before_a_position() {
        // Line 1: column 0 is a.ts 1:1, column 4 is a.ts 1:3. Line 2: b.ts 2:1.
        let json = br#"{"version":3,"sourceRoot":"src/","sources":["a.ts","/abs/b.ts"],"names":[],"mappings":"AAAA,IAAE;ACCF"}"#;
        let m = SourceMap::parse(json).expect("a map");
        assert_eq!(m.find(1, 1), Some(("src/a.ts", 1, 1)));
        assert_eq!(m.find(1, 4), Some(("src/a.ts", 1, 1)));
        assert_eq!(m.find(1, 40), Some(("src/a.ts", 1, 3)));
        assert_eq!(m.find(2, 3), Some(("/abs/b.ts", 2, 1)));
        assert_eq!(m.find(3, 1), None);
        assert_eq!(m.find(0, 1), None);
    }

    #[test]
    fn broken_maps_are_errors() {
        for (version, mappings) in [
            (2, ""),
            (3, "A!"),
            (3, "AA"),
            (3, "AAAAAA"),
            (3, "ACAA"),
            (3, "g"),
        ] {
            let json =
                format!(r#"{{"version":{version},"sources":["a"],"mappings":"{mappings}"}}"#);
            assert!(SourceMap::parse(json.as_bytes()).is_err(), "{mappings}");
        }
    }
}
