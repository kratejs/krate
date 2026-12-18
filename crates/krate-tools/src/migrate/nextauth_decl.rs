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

use super::nextauth::AUTH_DOCS;
use super::types::{FileKind, PlannedFile, Report};
use super::util::{fp, re};

re!(
    AUTH_DECL_MODULE,
    r#"declare\s+module\s*["']([^"']+)["']\s*\{"#
);
re!(
    AUTH_DECL_IMPORT,
    r#"(?m)^[ \t]*import\s[^;]*?["']([^"']+)["'][ \t]*;?[ \t]*\r?\n?|^[ \t]*import\s*["']([^"']+)["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(
    AUTH_DECL_IFACE,
    r"\binterface\s+(\w+)\s*(extends\s+[^{]+)?\{"
);
re!(AUTH_DECL_USER, r"^user\s*:\s*");
re!(
    AUTH_DECL_DEF_USE,
    r#"^\s*&\s*DefaultSession\s*\[\s*["']user["']\s*\]\s*$"#
);
re!(AUTH_DECL_IDENT, r"[\w$]+");
re!(AUTH_DECL_EMPTY_EXPORT, r"export\s*\{\s*\}\s*;?");

const AUTH_DECLARATION_PATH: &str = "src/types/krate-auth.d.ts";

/// The index of the brace closing the one at open in masked text.
fn match_brace(masked: &str, open: usize) -> Option<usize> {
    let b = masked.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The inside of a braced body as field lines without the common indent.
fn dedent_fields(body: &str) -> Vec<String> {
    let norm = body.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.trim_matches('\n').split('\n').collect();
    let indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    let mut out: Vec<String> = lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                l.get(indent..)
                    .unwrap_or(l)
                    .trim_end_matches([' ', '\t'])
                    .to_string()
            }
        })
        .collect();
    while out.first().is_some_and(String::is_empty) {
        out.remove(0);
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

fn blank_range(b: &mut [u8], from: usize, to: usize) {
    for c in &mut b[from..to] {
        if *c != b'\n' {
            *c = b' ';
        }
    }
}

fn lossy(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Converts a next-auth augmentation file; Err is the reason it cannot.
fn port_auth_declaration(src: &str) -> Result<String, String> {
    let masked = mask_comments(src);
    let mods: Vec<(usize, usize, String)> = AUTH_DECL_MODULE
        .captures_iter(&masked)
        .map(|c| {
            (
                c.get(0).map_or(0, |m| m.start()),
                c.get(0).map_or(0, |m| m.end()),
                c[1].to_string(),
            )
        })
        .collect();
    if mods.is_empty() {
        return Err("it has no declare module block".into());
    }
    let (mut session_fields, mut user_fields) = (Vec::new(), Vec::new());
    let (mut has_session, mut has_user) = (false, false);
    let mut rest = src.as_bytes().to_vec();
    for (m0, m1, name) in mods {
        if name != "next-auth" {
            return Err(format!(
                "it also augments {name}, which has no @krate/auth counterpart (the session token accepts extra claims without a declaration)"
            ));
        }
        let open = m1 - 1;
        let end = match_brace(&masked, open).ok_or("its braces do not balance")?;
        blank_range(&mut rest, m0, end + 1);
        let mut pos = open + 1;
        while pos < end {
            let Some(c) = AUTH_DECL_IFACE.captures(&masked[pos..end]) else {
                if !masked[pos..end].trim().is_empty() {
                    return Err(
                        "it has a statement other than an interface inside declare module".into(),
                    );
                }
                break;
            };
            let whole = c.get(0).expect("match");
            if !masked[pos..pos + whole.start()].trim().is_empty() {
                return Err(
                    "it has a statement other than an interface inside declare module".into(),
                );
            }
            let iname = c[1].to_string();
            if c.get(2).is_some() {
                return Err(format!("interface {iname} extends another type"));
            }
            let iopen = pos + whole.end() - 1;
            let iend = match match_brace(&masked, iopen) {
                Some(e) if e <= end => e,
                _ => return Err("its braces do not balance".into()),
            };
            match iname.as_str() {
                "Session" => {
                    session_fields.extend(session_user_fields(src, &masked, iopen + 1, iend)?);
                    has_session = true;
                }
                "User" => {
                    if masked[iopen..iend].contains("Default") {
                        return Err("interface User refers to a default type".into());
                    }
                    has_user = true;
                    user_fields.extend(dedent_fields(&src[iopen + 1..iend]));
                }
                _ => return Err(format!("interface {iname} has no @krate/auth counterpart")),
            }
            pos = iend + 1;
        }
    }
    if !has_session && !has_user {
        return Err("it declares nothing to convert".into());
    }
    let left = lossy(rest);
    let mut masked_left = mask_comments(&left).into_bytes();
    let mut imports = String::new();
    let ml_text = lossy(masked_left.clone());
    for c in AUTH_DECL_IMPORT.captures_iter(&ml_text) {
        let whole_m = c.get(0).expect("match");
        let spec_m = c.get(1).or_else(|| c.get(2)).expect("group");
        let spec = spec_m.as_str();
        let whole = left[whole_m.start()..whole_m.end()].trim_end_matches(['\r', '\n']);
        if spec == "next-auth" {
            let clause = whole.trim();
            let clause = clause.strip_prefix("import").unwrap_or(clause).trim();
            if let Some(i) = clause.rfind("from") {
                for n in AUTH_DECL_IDENT.find_iter(&clause[..i]) {
                    let n = n.as_str();
                    if n != "type" && n != "DefaultSession" && n != "DefaultUser" {
                        return Err(format!("it imports {n} from next-auth"));
                    }
                }
            }
        } else if spec.starts_with("next-auth/") || spec.starts_with("@auth/core") {
            return Err(format!("it imports {spec}"));
        } else {
            imports.push_str(whole);
            imports.push('\n');
        }
        let lb = left.as_bytes();
        for i in whole_m.start()..whole_m.end() {
            if lb[i] != b'\n' {
                masked_left[i] = b' ';
            }
        }
    }
    let ml = AUTH_DECL_EMPTY_EXPORT
        .replace_all(&lossy(masked_left), "")
        .into_owned();
    if !ml.trim().is_empty() {
        return Err("it declares more than the next-auth augmentation".into());
    }
    let mut b = String::new();
    if !imports.is_empty() {
        b.push_str(&imports);
        b.push('\n');
    }
    b.push_str("declare module '@krate/auth' {\n");
    let write = |b: &mut String, name: &str, fields: &[String]| {
        b.push_str(&format!("  interface {name} {{\n"));
        for f in fields {
            if f.is_empty() {
                b.push('\n');
            } else {
                b.push_str(&format!("    {f}\n"));
            }
        }
        b.push_str("  }\n");
    };
    if has_session {
        write(&mut b, "SessionUserExtensions", &session_fields);
    }
    if has_user {
        if has_session {
            b.push('\n');
        }
        write(&mut b, "UserExtensions", &user_fields);
    }
    b.push_str("}\n");
    if imports.is_empty() {
        b.push_str("\nexport {};\n");
    }
    Ok(b)
}

/// The fields of `user: { ... } & DefaultSession['user']` in interface
/// Session.
fn session_user_fields(
    src: &str,
    masked: &str,
    from: usize,
    to: usize,
) -> Result<Vec<String>, String> {
    let body = &masked[from..to];
    let lead = body.len() - body.trim_start_matches([' ', '\t', '\r', '\n']).len();
    let m = AUTH_DECL_USER
        .find(&body[lead..])
        .ok_or("interface Session declares something other than user")?;
    let mb = masked.as_bytes();
    let mut start = from + lead + m.end();
    while start < to && matches!(mb[start], b' ' | b'\t' | b'\n' | b'\r') {
        start += 1;
    }
    if start >= to || mb[start] != b'{' {
        return Err("Session.user is not an object type".into());
    }
    let close = match match_brace(masked, start) {
        Some(c) if c <= to => c,
        _ => return Err("its braces do not balance".into()),
    };
    let tail = masked[close + 1..to].trim().trim_end_matches(';');
    if !tail.is_empty() && !AUTH_DECL_DEF_USE.is_match(tail) {
        return Err(format!(
            "Session.user combines the object with {}",
            tail.trim()
        ));
    }
    Ok(dedent_fields(&src[start + 1..close]))
}

/// Plans the converted augmentation and moves the original aside, or leaves
/// a manual item that quotes it.
pub(crate) fn plan_auth_declaration(rep: &mut Report, rel: &str, data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    match port_auth_declaration(&text) {
        Err(why) => {
            let mut quote = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if quote.len() > 600 {
                let mut cut = 600;
                while !quote.is_char_boundary(cut) {
                    cut -= 1;
                }
                quote = format!("{}...", &quote[..cut]);
            }
            rep.manual(
                rel,
                format!("type declarations that augment next-auth were not converted ({why}): {quote}"),
                format!("declare the extra fields on SessionUserExtensions in `declare module '@krate/auth'`, or delete the file ({AUTH_DOCS})"),
            );
        }
        Ok(out) => {
            let dir = fp::dir(rel);
            let target = if dir != "." && dir != "src/types" {
                format!("{dir}/krate-auth.d.ts")
            } else {
                AUTH_DECLARATION_PATH.to_string()
            };
            let mut f = PlannedFile::new(FileKind::Module, rel, target).with_content(out);
            f.rewrites.push(format!("next-auth augmentation became @krate/auth SessionUserExtensions/UserExtensions ({AUTH_DOCS})"));
            rep.files.push(f);
            rep.move_aside.push(rel.to_string());
        }
    }
}
