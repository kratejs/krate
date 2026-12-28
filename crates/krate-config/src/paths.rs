//! Go's path/filepath on strings, with `/` separators on every platform, so
//! resolved paths print byte for byte as Go prints them on Unix.
//!
//! On Windows both separators are accepted, a drive (`C:`) or share
//! (`//server/share`) is kept as the root `..` cannot leave, and names
//! compare without case. The rules take the platform as an argument, so the
//! Windows ones are tested everywhere.

use std::borrow::Cow;

pub const SEP: char = '/';

const WINDOWS: bool = cfg!(windows);

/// filepath.IsAbs (Unix and Windows).
pub fn is_abs(p: &str) -> bool {
    p.starts_with('/')
        || p.starts_with('\\')
        || (p.len() >= 3
            && p.as_bytes()[0].is_ascii_alphabetic()
            && p.as_bytes()[1] == b':'
            && matches!(p.as_bytes()[2], b'/' | b'\\'))
}

/// `p` with `/` separators, and the length of its volume name.
fn split(p: &str, windows: bool) -> (Cow<'_, str>, usize) {
    if !windows {
        return (Cow::Borrowed(p), 0);
    }
    let p = krate_diag::paths::strip_verbatim_str(p).replace('\\', "/");
    let b = p.as_bytes();
    let vol = if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        2
    } else if let Some(unc) = p.strip_prefix("//").filter(|r| !r.starts_with('/')) {
        // //server/share
        let mut names = unc.splitn(3, '/');
        match (names.next(), names.next()) {
            (Some(server), Some(share)) if !share.is_empty() => 3 + server.len() + share.len(),
            _ => 0,
        }
    } else {
        0
    };
    (Cow::Owned(p), vol)
}

/// filepath.Clean.
pub fn clean(p: &str) -> String {
    clean_on(p, WINDOWS)
}

fn clean_on(p: &str, windows: bool) -> String {
    let (p, vol) = split(p, windows);
    let (vol, p) = p.split_at(vol);
    if p.is_empty() && vol.len() > 2 {
        return vol.into();
    }
    format!("{vol}{}", clean_slash(p))
}

fn clean_slash(p: &str) -> String {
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
    join_on(parts, WINDOWS)
}

fn join_on(parts: &[&str], windows: bool) -> String {
    let non_empty: Vec<&str> = parts.iter().copied().filter(|s| !s.is_empty()).collect();
    if non_empty.is_empty() {
        return String::new();
    }
    clean_on(&non_empty.join("/"), windows)
}

pub fn join2(a: &str, b: &str) -> String {
    join(&[a, b])
}

/// filepath.Dir.
pub fn dir(p: &str) -> String {
    dir_on(p, WINDOWS)
}

fn dir_on(p: &str, windows: bool) -> String {
    let (p, vol) = split(p, windows);
    let (vol, p) = p.split_at(vol);
    if p.is_empty() && vol.len() > 2 {
        return vol.into();
    }
    let i = p.rfind('/').map_or(0, |i| i + 1);
    format!("{vol}{}", clean_slash(&p[..i]))
}

/// filepath.Base.
pub fn base(p: &str) -> String {
    base_on(p, WINDOWS)
}

fn base_on(p: &str, windows: bool) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let (p, vol) = split(p, windows);
    let t = p[vol..].trim_end_matches('/');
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
    ext_on(p, WINDOWS)
}

fn ext_on(p: &str, windows: bool) -> &str {
    let bytes = p.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i] == b'/' || (windows && bytes[i] == b'\\') {
            break;
        }
        if bytes[i] == b'.' {
            return &p[i..];
        }
    }
    ""
}

/// filepath.FromSlash: `/` is the separator here on every platform.
pub fn from_slash(p: &str) -> String {
    p.to_string()
}

/// filepath.ToSlash.
pub fn to_slash(p: &str) -> String {
    if WINDOWS {
        p.replace('\\', "/")
    } else {
        p.to_string()
    }
}

/// filepath.Rel, with `/` separators.
pub fn rel(basepath: &str, targpath: &str) -> Result<String, String> {
    rel_on(basepath, targpath, WINDOWS)
}

fn rel_on(basepath: &str, targpath: &str, windows: bool) -> Result<String, String> {
    let same = |a: &str, b: &str| a == b || (windows && a.eq_ignore_ascii_case(b));
    let base = clean_on(basepath, windows);
    let targ = clean_on(targpath, windows);
    if same(&targ, &base) {
        return Ok(".".into());
    }
    let (base_vol, targ_vol) = (split(&base, windows).1, split(&targ, windows).1);
    let base_slashed = is_abs(&base);
    let targ_slashed = is_abs(&targ);
    if base_slashed != targ_slashed || !same(&base[..base_vol], &targ[..targ_vol]) {
        return Err(format!("Rel: can't make {targpath} relative to {basepath}"));
    }
    let base = if base == "." { "" } else { &base[base_vol..] };
    let targ = &targ[targ_vol..];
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
        if !same(&targ[t0..ti], &base[b0..bi]) {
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

    #[test]
    fn windows_paths_keep_their_volume() {
        for (p, want) in [
            (r"C:\dev\app", "C:/dev/app"),
            (r"C:\dev\app/../out", "C:/dev/out"),
            (r"C:\..\..\x", "C:/x"),
            (r"C:\", "C:/"),
            (r"\\?\C:\dev\app", "C:/dev/app"),
            (r"\\server\share\a\..\..\b", "//server/share/b"),
            (r"\\server\share", "//server/share"),
            (r".\site\", "site"),
            ("../a", "../a"),
        ] {
            assert_eq!(clean_on(p, true), want, "{p}");
        }
        assert_eq!(join_on(&[r"C:\dev\app", "../out"], true), "C:/dev/out");
        assert_eq!(dir_on(r"C:\dev\app\a.ts", true), "C:/dev/app");
        assert_eq!(dir_on(r"C:\a.ts", true), "C:/");
        assert_eq!(dir_on("C:/", true), "C:/");
        assert_eq!(
            base_on(r"C:\dev\app\krate.config.ts", true),
            "krate.config.ts"
        );
        assert_eq!(base_on(r"C:\", true), "/");
        assert_eq!(ext_on(r"C:\dev.d\Makefile", true), "");
        assert_eq!(clean_on(r"a\b", false), r"a\b");
    }

    #[test]
    fn windows_relative_paths_ignore_case_and_separators() {
        let rel = |a, b| rel_on(a, b, true);
        assert_eq!(
            rel(r"C:\dev\app", "c:/Dev/app/src/pages").unwrap(),
            "src/pages"
        );
        assert_eq!(rel(r"C:\dev\app", r"C:\dev\shared").unwrap(), "../shared");
        assert_eq!(rel(r"C:\dev\app", r"c:\dev\APP").unwrap(), ".");
        assert_eq!(rel(r"C:\", r"C:\a").unwrap(), "a");
        assert!(rel(r"C:\dev", r"D:\dev").is_err());
        assert!(rel_on("/dev/app", "/dev/APP", false).unwrap() == "../APP");
    }
}
