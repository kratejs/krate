//! Go's path/filepath on strings (Unix semantics), so resolved paths print
//! byte for byte as Go prints them.

pub const SEP: char = '/';

/// filepath.IsAbs (Unix and Windows).
pub fn is_abs(p: &str) -> bool {
    p.starts_with('/')
        || p.starts_with('\\')
        || (p.len() >= 3
            && p.as_bytes()[0].is_ascii_alphabetic()
            && p.as_bytes()[1] == b':'
            && matches!(p.as_bytes()[2], b'/' | b'\\'))
}

/// filepath.Clean.
pub fn clean(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let rooted = p.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !rooted {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    let joined = out.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

/// filepath.Join.
pub fn join(parts: &[&str]) -> String {
    let non_empty: Vec<&str> = parts.iter().copied().filter(|s| !s.is_empty()).collect();
    if non_empty.is_empty() {
        return String::new();
    }
    clean(&non_empty.join("/"))
}

pub fn join2(a: &str, b: &str) -> String {
    join(&[a, b])
}

/// filepath.Dir.
pub fn dir(p: &str) -> String {
    let i = p.rfind('/').map_or(0, |i| i + 1);
    clean(&p[..i])
}

/// filepath.Base.
pub fn base(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return "/".into();
    }
    match t.rfind('/') {
        Some(i) => t[i + 1..].to_string(),
        None => t.to_string(),
    }
}

/// filepath.Ext.
pub fn ext(p: &str) -> &str {
    let bytes = p.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i] == b'/' {
            break;
        }
        if bytes[i] == b'.' {
            return &p[i..];
        }
    }
    ""
}

/// filepath.FromSlash / ToSlash are identity on Unix.
pub fn from_slash(p: &str) -> String {
    p.to_string()
}

pub fn to_slash(p: &str) -> String {
    p.to_string()
}

/// filepath.Rel.
pub fn rel(basepath: &str, targpath: &str) -> Result<String, String> {
    let base = clean(basepath);
    let targ = clean(targpath);
    if targ == base {
        return Ok(".".into());
    }
    let base = if base == "." { String::new() } else { base };
    let base_slashed = is_abs(&base);
    let targ_slashed = is_abs(&targ);
    if base_slashed != targ_slashed {
        return Err(format!("Rel: can't make {targpath} relative to {basepath}"));
    }
    let bl = base.len();
    let tl = targ.len();
    let (b, t) = (base.as_bytes(), targ.as_bytes());
    let (mut b0, mut bi, mut t0, mut ti) = (0usize, 0usize, 0usize, 0usize);
    loop {
        while bi < bl && b[bi] != b'/' {
            bi += 1;
        }
        while ti < tl && t[ti] != b'/' {
            ti += 1;
        }
        if targ[t0..ti] != base[b0..bi] {
            break;
        }
        if bi < bl {
            bi += 1;
        }
        if ti < tl {
            ti += 1;
        }
        b0 = bi;
        t0 = ti;
    }
    if &base[b0..bi] == ".." {
        return Err(format!("Rel: can't make {targpath} relative to {basepath}"));
    }
    if b0 != bl {
        let seps = base[b0..bl].matches('/').count();
        let mut buf = String::from("..");
        for _ in 0..seps {
            buf.push_str("/..");
        }
        if t0 != tl {
            buf.push('/');
            buf.push_str(&targ[t0..]);
        }
        return Ok(buf);
    }
    Ok(targ[t0..].to_string())
}

/// filepath.Abs against the process working directory.
pub fn abs(p: &str) -> String {
    abs_from(&getwd(), p)
}

/// filepath.Abs against the working directory cwd.
pub fn abs_from(cwd: &str, p: &str) -> String {
    if is_abs(p) {
        return clean(p);
    }
    join2(cwd, p)
}

/// os.Getwd: $PWD when it names the current directory, else the real path.
pub fn getwd() -> String {
    let real = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Ok(pwd) = std::env::var("PWD")
        && is_abs(&pwd)
        && same_file(&pwd, ".")
    {
        return pwd;
    }
    real
}

#[cfg(unix)]
fn same_file(a: &str, b: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(_a: &str, _b: &str) -> bool {
    false
}

/// Whether a URL path names a content-hashed build asset (cached
/// forever): `/assets/[dir/]<name>-<hash>.<ext>` with a hash of at least
/// eight `[A-Za-z0-9_-]` characters (Rolldown's base64url hashes contain
/// `-`), or an image variant `/_krate/images/<hex>_q<n>_<n>.<ext>`.
pub fn is_hashed_asset(url: &str) -> bool {
    if let Some(rest) = url.strip_prefix("/_krate/images/") {
        let Some((stem, ext)) = rest.rsplit_once('.') else {
            return false;
        };
        let parts: Vec<&str> = stem.split('_').collect();
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        return !rest.contains('/')
            && !ext.is_empty()
            && ext
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && parts.len() == 3
            && parts[0].len() >= 8
            && parts[0]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && parts[1].strip_prefix('q').is_some_and(digits)
            && digits(parts[2]);
    }
    let Some(rest) = url.strip_prefix("/assets/") else {
        return false;
    };
    let name = rest.rsplit('/').next().unwrap_or(rest);
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let hash_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    // A '-' after a non-empty name, then eight or more hash characters.
    stem.char_indices().any(|(i, c)| {
        c == '-' && i > 0 && stem.len() - i > 8 && stem[i + 1..].bytes().all(hash_char)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_filepath() {
        assert_eq!(clean("a/../../b/./c/"), "../b/c");
        assert_eq!(clean("/../a"), "/a");
        assert_eq!(join(&["/x", "", "../y"]), "/y");
        assert_eq!(dir("/a/b/c.ts"), "/a/b");
        assert_eq!(dir("c.ts"), ".");
        assert_eq!(base("/a/b/"), "b");
        assert_eq!(ext("a/b.c/d"), "");
        assert_eq!(ext("x.config.ts"), ".ts");
        assert_eq!(rel("/a/b", "/a/b/c/d").unwrap(), "c/d");
        assert_eq!(rel("/a/b", "/a/x").unwrap(), "../x");
        assert_eq!(rel("/a/b", "/a/b").unwrap(), ".");
    }
}
