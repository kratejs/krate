//! next-auth declaration ports and the comment masker.

/// s with comments blanked (newlines kept); strings are left as they are.
pub(crate) fn mask_comments(s: &str) -> String {
    let mut b = s.as_bytes().to_vec();
    let n = b.len();
    let mut i = 0;
    while i < n {
        if b[i] == b'/' && i + 1 < n && b[i + 1] == b'/' {
            while i < n && b[i] != b'\n' {
                b[i] = b' ';
                i += 1;
            }
            continue;
        } else if b[i] == b'/' && i + 1 < n && b[i + 1] == b'*' {
            let mut j = i + 2;
            while j + 1 < n && !(b[j] == b'*' && b[j + 1] == b'/') {
                j += 1;
            }
            let end = (j + 2).min(n);
            for k in &mut b[i..end] {
                if *k != b'\n' {
                    *k = b' ';
                }
            }
            i = end;
            continue;
        } else if b[i] == b'\'' || b[i] == b'"' || b[i] == b'`' {
            let q = b[i];
            i += 1;
            while i < n && b[i] != q {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
        }
        i += 1;
    }
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}
