//! The order routes are tried in, shared by the production server and the
//! dev server: more specific first, segment by segment (static, then a
//! param, then a catch-all, then an optional catch-all), and a route that
//! ends before another's next segment first (`/docs` before
//! `/docs/[[...rest]]`, `/` before `/[[...rest]]`).

/// One segment of a route pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteSegment {
    Static,
    Param,
    CatchAll,
    OptionalCatchAll,
}

/// The sort key of a route from its segments (smaller is tried first).
pub fn rank(segments: impl IntoIterator<Item = RouteSegment>) -> Vec<u8> {
    let mut k: Vec<u8> = segments
        .into_iter()
        .map(|s| match s {
            RouteSegment::Static => 1,
            RouteSegment::Param => 2,
            RouteSegment::CatchAll => 3,
            RouteSegment::OptionalCatchAll => 4,
        })
        .collect();
    // The end of the pattern ranks before any segment.
    k.push(0);
    k
}

/// The segment kind of one pattern segment (`blog`, `[id]`, `[...all]`,
/// `[[...rest]]`).
pub fn segment(seg: &str) -> RouteSegment {
    match seg.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        None => RouteSegment::Static,
        Some(inner) if inner.starts_with('[') && inner.ends_with(']') => {
            RouteSegment::OptionalCatchAll
        }
        Some(inner) if inner.starts_with("...") => RouteSegment::CatchAll,
        Some(_) => RouteSegment::Param,
    }
}

/// The sort key of a route pattern (`/blog/[slug]`).
pub fn pattern_rank(pattern: &str) -> Vec<u8> {
    rank(pattern.split('/').filter(|s| !s.is_empty()).map(segment))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specific_routes_and_ends_first() {
        let mut v = vec![
            "/[[...rest]]",
            "/blog/[slug]",
            "/[...all]",
            "/blog/new",
            "/",
            "/docs/[[...rest]]",
            "/docs",
        ];
        v.sort_by_key(|p| pattern_rank(p));
        assert_eq!(
            v,
            [
                "/",
                "/docs",
                "/blog/new",
                "/blog/[slug]",
                "/docs/[[...rest]]",
                "/[...all]",
                "/[[...rest]]"
            ]
        );
    }
}
