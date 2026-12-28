//! Go's path/filepath on strings for the host OS, so resolved paths print
//! byte for byte as Go prints them. On Windows both separators are accepted,
//! `\` is produced, and drive letters and UNC volumes are kept.

#[cfg(windows)]
pub const SEP: u8 = b'\\';
#[cfg(not(windows))]
pub const SEP: u8 = b'/';

/// os.IsPathSeparator.
#[inline]
pub fn is_sep(c: u8) -> bool {
    #[cfg(windows)]
    {
        c == b'\\' || c == b'/'
    }
    #[cfg(not(windows))]
    {
        c == b'/'
    }
}

/// Length of the leading volume name ("C:", `\\host\share`); 0 on Unix.
pub fn volume_name_len(p: &str) -> usize {
    #[cfg(windows)]
    {
        let b = p.as_bytes();
        if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
            return 2;
        }
        // UNC: \\host\share
        if b.len() >= 5 && is_sep(b[0]) && is_sep(b[1]) && !is_sep(b[2]) && b[2] != b'.' {
            let mut n = 3;
            while n < b.len() && !is_sep(b[n]) {
                n += 1;
            }
            if n < b.len() {
                n += 1;
                let start = n;
                while n < b.len() && !is_sep(b[n]) {
                    n += 1;
                }
                if n > start {
                    return n;
                }
            }
        }
        0
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        0
    }
}

/// filepath.IsAbs.
pub fn is_abs(p: &str) -> bool {
    #[cfg(windows)]
    {
        let l = volume_name_len(p);
        if l == 0 {
            return false;
        }
        let b = p.as_bytes();
        if l > 2 {
            return true;
        }
        b.len() > l && is_sep(b[l])
    }
    #[cfg(not(windows))]
    {
        p.starts_with('/')
    }
}

/// filepath.Clean.
pub fn clean(path: &str) -> String {
    let vol_len = volume_name_len(path);
    let vol = &path[..vol_len];
    let p = &path.as_bytes()[vol_len..];
    if p.is_empty() {
        let ob = path.as_bytes();
        if vol_len > 1 && is_sep(ob[0]) && is_sep(ob[1]) {
            return from_slash(path);
        }
        return format!("{path}.");
    }
    let rooted = is_sep(p[0]);
    let n = p.len();
    let mut out: Vec<u8> = Vec::with_capacity(n);
    let (mut r, mut dotdot) = (0usize, 0usize);
    if rooted {
        out.push(SEP);
        r = 1;
        dotdot = 1;
    }
    while r < n {
        if is_sep(p[r]) || (p[r] == b'.' && (r + 1 == n || is_sep(p[r + 1]))) {
            r += 1;
        } else if p[r] == b'.' && p.get(r + 1) == Some(&b'.') && (r + 2 == n || is_sep(p[r + 2])) {
            r += 2;
            if out.len() > dotdot {
                let mut w = out.len() - 1;
                while w > dotdot && !is_sep(out[w]) {
                    w -= 1;
                }
                out.truncate(w);
            } else if !rooted {
                if !out.is_empty() {
                    out.push(SEP);
                }
                out.extend_from_slice(b"..");
                dotdot = out.len();
            }
        } else {
            if (rooted && out.len() != 1) || (!rooted && !out.is_empty()) {
                out.push(SEP);
            }
            while r < n && !is_sep(p[r]) {
                out.push(p[r]);
                r += 1;
            }
        }
    }
    if out.is_empty() {
        out.push(b'.');
    }
    let s = String::from_utf8(out).unwrap_or_default();
    format!("{vol}{s}")
}

/// filepath.Join.
pub fn join(parts: &[&str]) -> String {
    let mut buf = String::new();
    let mut any = false;
    for p in parts {
        if p.is_empty() {
            continue;
        }
        if any {
            buf.push(SEP as char);
        }
        buf.push_str(p);
        any = true;
    }
    if !any {
        return String::new();
    }
    clean(&buf)
}

pub fn join2(a: &str, b: &str) -> String {
    join(&[a, b])
}

/// filepath.Dir.
pub fn dir(p: &str) -> String {
    let vl = volume_name_len(p);
    let b = p.as_bytes();
    let mut i = b.len();
    while i > vl && !is_sep(b[i - 1]) {
        i -= 1;
    }
    let d = clean(&p[vl..i]);
    if d == "." && vl > 2 {
        return p[..vl].to_string();
    }
    format!("{}{}", &p[..vl], d)
}

/// filepath.Base.
pub fn base(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let mut s = p;
    while s.as_bytes().last().is_some_and(|c| is_sep(*c)) {
        s = &s[..s.len() - 1];
    }
    s = &s[volume_name_len(s)..];
    let b = s.as_bytes();
    let mut i = b.len();
    while i > 0 && !is_sep(b[i - 1]) {
        i -= 1;
    }
    let s = &s[i..];
    if s.is_empty() {
        return (SEP as char).to_string();
    }
    s.to_string()
}

/// filepath.Ext.
pub fn ext(p: &str) -> &str {
    let b = p.as_bytes();
    let mut i = b.len();
    while i > 0 && !is_sep(b[i - 1]) {
        i -= 1;
        if b[i] == b'.' {
            return &p[i..];
        }
    }
    ""
}

/// filepath.ToSlash.
pub fn to_slash(p: &str) -> String {
    if SEP == b'/' {
        return p.to_string();
    }
    p.replace(SEP as char, "/")
}

/// filepath.FromSlash.
pub fn from_slash(p: &str) -> String {
    if SEP == b'/' {
        return p.to_string();
    }
    p.replace('/', &(SEP as char).to_string())
}

fn same_word(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// filepath.Rel.
pub fn rel(basepath: &str, targpath: &str) -> Result<String, String> {
    let base_vol = &basepath[..volume_name_len(basepath)];
    let targ_vol = &targpath[..volume_name_len(targpath)];
    let base_c = clean(basepath);
    let targ_c = clean(targpath);
    if same_word(&targ_c, &base_c) {
        return Ok(".".into());
    }
    let mut base = &base_c[base_vol.len()..];
    let targ = &targ_c[targ_vol.len()..];
    let sep_str = (SEP as char).to_string();
    if base == "." {
        base = "";
    } else if base.is_empty() && volume_name_len(base_vol) > 2 {
        base = &sep_str;
    }
    let base_slashed = base.as_bytes().first() == Some(&SEP);
    let targ_slashed = targ.as_bytes().first() == Some(&SEP);
    if base_slashed != targ_slashed || !same_word(base_vol, targ_vol) {
        return Err(format!("Rel: can't make {targpath} relative to {basepath}"));
    }
    let (bb, tb) = (base.as_bytes(), targ.as_bytes());
    let (bl, tl) = (bb.len(), tb.len());
    let (mut b0, mut bi, mut t0, mut ti) = (0, 0, 0, 0);
    loop {
        while bi < bl && bb[bi] != SEP {
            bi += 1;
        }
        while ti < tl && tb[ti] != SEP {
            ti += 1;
        }
        if !same_word(&targ[t0..ti], &base[b0..bi]) {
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
        let seps = base[b0..bl].bytes().filter(|c| *c == SEP).count();
        let mut out = String::from("..");
        for _ in 0..seps {
            out.push(SEP as char);
            out.push_str("..");
        }
        if t0 != tl {
            out.push(SEP as char);
            out.push_str(&targ[t0..]);
        }
        return Ok(out);
    }
    Ok(targ[t0..].to_string())
}

/// filepath.EvalSymlinks for an absolute path: the real path, or an error
/// when it does not exist. On Windows junctions are followed (Go's
/// winsymlink=0, set in packages/compiler/go.mod) and the `\\?\` prefix that
/// canonicalize adds is removed.
pub fn eval_symlinks(p: &str) -> Result<String, String> {
    let real = krate_diag::paths::canonicalize(p).map_err(|e| e.to_string())?;
    let s = real.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return Ok(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return Ok(rest.to_string());
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn go_filepath_unix() {
        assert_eq!(clean("a/../../b/./c//"), "../b/c");
        assert_eq!(clean("/../a"), "/a");
        assert_eq!(clean(""), ".");
        assert_eq!(join(&["/a", "", "../b"]), "/b");
        assert_eq!(dir("/a/b/c.ts"), "/a/b");
        assert_eq!(dir("c.ts"), ".");
        assert_eq!(dir("/"), "/");
        assert_eq!(base("/a/b/"), "b");
        assert_eq!(base("/"), "/");
        assert_eq!(ext("a/b.c/d"), "");
        assert_eq!(ext("x.d.ts"), ".ts");
        assert_eq!(rel("/a/b", "/a/b/c/d").unwrap(), "c/d");
        assert_eq!(rel("/a/b/x", "/a/c").unwrap(), "../../c");
        assert!(rel("a", "/b").is_err());
    }
}
