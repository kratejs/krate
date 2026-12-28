//! Maps URL paths without a file to the page of a dynamic route.

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Segment {
    // The order is the specificity: an earlier kind wins.
    Static(String),
    Param(String),
    Rest(String),
    OptionalRest(String),
}

impl Segment {
    fn rank(&self) -> u8 {
        match self {
            Self::Static(_) => 0,
            Self::Param(_) => 1,
            Self::Rest(_) => 2,
            Self::OptionalRest(_) => 3,
        }
    }
}

fn parse_pattern(pattern: &str) -> Result<Vec<Segment>, String> {
    if !pattern.starts_with('/') {
        return Err(format!("pattern {pattern:?} must start with /"));
    }
    let trimmed = pattern.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let count = trimmed.split('/').count();
    let mut out = Vec::with_capacity(count);
    for (i, part) in trimmed.split('/').enumerate() {
        let inside = |open: &str, close: &str| {
            let name = part.strip_prefix(open)?.strip_suffix(close)?;
            (!name.is_empty()).then(|| name.to_owned())
        };
        let one = |name: &String| !name.contains(['[', ']', '.']);
        let segment = if part.is_empty() {
            return Err(format!("pattern {pattern:?} has an empty segment"));
        } else if let Some(name) = inside("[[...", "]]") {
            Segment::OptionalRest(name)
        } else if let Some(name) = inside("[...", "]") {
            Segment::Rest(name)
        } else if let Some(name) = inside("[", "]").filter(one) {
            Segment::Param(name)
        } else if part.contains(['[', ']']) {
            return Err(format!(
                "pattern {pattern:?}: segment {part:?} is not [param], [...rest] or [[...rest]]"
            ));
        } else {
            Segment::Static(part.into())
        };
        if i + 1 < count && matches!(segment, Segment::Rest(_) | Segment::OptionalRest(_)) {
            return Err(format!(
                "pattern {pattern:?}: a catch-all segment must be last"
            ));
        }
        out.push(segment);
    }
    Ok(out)
}

/// Checks a route pattern.
pub fn check_pattern(pattern: &str) -> Result<(), String> {
    parse_pattern(pattern).map(drop)
}

/// Names and values.
pub type Params = Vec<(String, String)>;

/// Resolves paths against route patterns, the most specific first.
#[derive(Debug, Clone, Default)]
pub struct RouteMatcher {
    routes: Vec<(Vec<Segment>, String)>,
}

impl RouteMatcher {
    /// Compiles `(pattern, file)` pairs. Equally specific patterns keep their
    /// order.
    pub fn new<'a>(routes: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, String> {
        let mut out = Vec::new();
        for (pattern, file) in routes {
            out.push((parse_pattern(pattern)?, file.to_owned()));
        }
        out.sort_by(|(a, _), (b, _)| {
            a.iter()
                .map(Segment::rank)
                .zip(b.iter().map(Segment::rank))
                .map(|(x, y)| x.cmp(&y))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| b.len().cmp(&a.len()))
        });
        Ok(Self { routes: out })
    }

    /// The file for a cleaned URL path, and the params the path has.
    pub fn find(&self, path: &str) -> Option<(&str, Params)> {
        let trimmed = path.trim_matches('/');
        let parts: Vec<&str> = if trimmed.is_empty() {
            Vec::new()
        } else {
            trimmed.split('/').collect()
        };
        self.routes
            .iter()
            .find_map(|(segments, file)| Some((file.as_str(), matches(segments, &parts)?)))
    }
}

/// The params of a path that a pattern matches.
fn matches(segments: &[Segment], parts: &[&str]) -> Option<Params> {
    let mut params = Params::new();
    for (i, s) in segments.iter().enumerate() {
        let part = parts.get(i);
        let rest = || parts.get(i..).unwrap_or_default().join("/");
        match s {
            Segment::Rest(name) => {
                part?;
                params.push((name.clone(), rest()));
                return Some(params);
            }
            Segment::OptionalRest(name) => {
                params.push((name.clone(), rest()));
                return Some(params);
            }
            Segment::Param(name) => params.push((name.clone(), (*part?).to_owned())),
            Segment::Static(text) if part == Some(&text.as_str()) => {}
            Segment::Static(_) => return None,
        }
    }
    (segments.len() == parts.len()).then_some(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_specific_route_wins() {
        let m = RouteMatcher::new([
            ("/[[...all]]", "all"),
            ("/tasks/[id]", "task"),
            ("/tasks/new", "new"),
            ("/docs/[...path]", "docs"),
            ("/tasks/[id]/edit", "edit"),
        ])
        .expect("patterns");
        for (path, file) in [
            ("/tasks/new", "new"),
            ("/tasks/42", "task"),
            ("/tasks/42/", "task"),
            ("/tasks/42/edit", "edit"),
            ("/docs/a/b", "docs"),
            ("/docs", "all"),
            ("/", "all"),
        ] {
            assert_eq!(m.find(path).map(|f| f.0), Some(file), "{path}");
        }
        let one = RouteMatcher::new([("/a/[b]", "f")]).expect("pattern");
        assert_eq!(one.find("/a"), None);
        assert_eq!(one.find("/a/b/c"), None);
        let params = |path: &str| m.find(path).map(|f| f.1).unwrap_or_default();
        assert_eq!(params("/tasks/42/edit"), [("id".into(), "42".into())]);
        assert_eq!(params("/docs/a/b"), [("path".into(), "a/b".into())]);
        assert_eq!(params("/"), [("all".into(), String::new())]);
    }

    #[test]
    fn bad_patterns() {
        for bad in [
            "tasks",
            "/a//b",
            "/[...x]/y",
            "/[a.b]",
            "/x[y]",
            "/[]",
            "/[[...]]",
        ] {
            assert!(check_pattern(bad).is_err(), "{bad}");
        }
    }
}
