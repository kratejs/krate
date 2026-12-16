//! Which browser fixtures use class components, `React.lazy` or `useId`
//! (shared by tests/nojs.rs and tests/browser_differential.rs).

/// Whether `src` names `ident` followed by a non-identifier character.
fn word_at(src: &str, ident: &str) -> bool {
    src.strip_prefix(ident).is_some_and(|rest| {
        !rest
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$')
    })
}

/// The selection of scripts/render-nojs.mjs: `extends [React.][Pure]Component`,
/// `lazy(` or `useId(`.
pub fn uses_features(src: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let call = |name: &str| {
        src.match_indices(name)
            .any(|(i, _)| !src[..i].chars().next_back().is_some_and(is_ident))
    };
    if call("lazy(") || call("useId(") {
        return true;
    }
    src.match_indices("extends").any(|(i, _)| {
        let rest = src[i + "extends".len()..].trim_start();
        let rest = rest.strip_prefix("React.").unwrap_or(rest);
        let rest = rest.strip_prefix("Pure").unwrap_or(rest);
        word_at(rest, "Component")
    })
}
