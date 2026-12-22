//! Maps URL paths without a file to the page of a dynamic route.

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Segment {
    // The order is the specificity: an earlier kind wins.
    Static(String),
    Param,
    Rest,
    OptionalRest,
}

impl Segment {
    fn rank(&self) -> u8 {
        match self {
            Self::Static(_) => 0,
            Self::Param => 1,
            Self::Rest => 2,
            Self::OptionalRest => 3,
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
            part.strip_prefix(open)
                .and_then(|p| p.strip_suffix(close))
                .is_some_and(|name| !name.is_empty())
        };
        let segment = if part.is_empty() {
            return Err(format!("pattern {pattern:?} has an empty segment"));
        } else if inside("[[...", "]]") {
            Segment::OptionalRest
        } else if inside("[...", "]") {
            Segment::Rest
        } else if inside("[", "]") && !part[1..part.len() - 1].contains(['[', ']', '.']) {
            Segment::Param
        } else if part.contains(['[', ']']) {
            return Err(format!(
                "pattern {pattern:?}: segment {part:?} is not [param], [...rest] or [[...rest]]"
            ));
        } else {
            Segment::Static(part.into())
        };
        if i + 1 < count && matches!(segment, Segment::Rest | Segment::OptionalRest) {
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

    /// The file for a cleaned URL path.
    pub fn find(&self, path: &str) -> Option<&str> {
        let trimmed = path.trim_matches('/');
        let parts: Vec<&str> = if trimmed.is_empty() {
            Vec::new()
        } else {
            trimmed.split('/').collect()
        };
        self.routes
            .iter()
            .find(|(segments, _)| matches(segments, &parts))
            .map(|(_, file)| file.as_str())
    }
}

fn matches(segments: &[Segment], parts: &[&str]) -> bool {
    for (i, s) in segments.iter().enumerate() {
        let ok = match s {
            Segment::Rest => return parts.len() > i,
            Segment::OptionalRest => return true,
            Segment::Param => i < parts.len(),
            Segment::Static(text) => parts.get(i) == Some(&text.as_str()),
        };
        if !ok {
            return false;
        }
    }
    segments.len() == parts.len()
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
            assert_eq!(m.find(path), Some(file), "{path}");
        }
        let one = RouteMatcher::new([("/a/[b]", "f")]).expect("pattern");
        assert_eq!(one.find("/a"), None);
        assert_eq!(one.find("/a/b/c"), None);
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
