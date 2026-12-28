//! HTML minification for `minify: true`, kept safe for rendering and
//! hydration: comments go except the build's markers (`k:`, `krate...`,
//! their closing forms), React's (`<!-- -->`, `$`) and conditional ones; whitespace runs become
//! one character; whitespace between tags that render nothing (the head's
//! tags, `<html>`, `<body>`, scripts) goes. `<pre>`, `<textarea>`,
//! `<script>` and `<style>` keep their content as written.

/// Tags whose neighbouring whitespace never renders.
const SILENT: &[&str] = &[
    "html", "head", "body", "meta", "link", "title", "base", "script", "style", "noscript",
    "template", "!doctype",
];

/// Elements whose content is kept byte for byte.
const RAW: &[&str] = &["pre", "textarea", "script", "style"];

fn is_marker(comment: &str) -> bool {
    // React's text separators (`<!-- -->`) and Suspense markers (`$`).
    if comment.trim().is_empty() {
        return true;
    }
    let c = comment.trim_start_matches('/');
    c.starts_with("k:") || c.starts_with("krate") || c.starts_with('[') || c.starts_with('$')
}

/// The lowercase tag name at `s` (which starts after `<` or `</`).
fn tag_name(s: &str) -> String {
    s.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '!')
        .collect::<String>()
        .to_ascii_lowercase()
}

pub fn minify(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    let b = html.as_bytes();
    // The last tag written, for whitespace between tags.
    let mut last_tag = String::new();
    while i < b.len() {
        if b[i] == b'<' {
            if html[i..].starts_with("<!--") {
                let end = html[i + 4..].find("-->").map_or(b.len(), |e| i + 4 + e + 3);
                let body = &html[i + 4..end.saturating_sub(3).max(i + 4)];
                if is_marker(body) {
                    out.push_str(&html[i..end]);
                }
                i = end;
                continue;
            }
            let closing = html[i + 1..].starts_with('/');
            let name = tag_name(&html[i + 1 + closing as usize..]);
            let end = match html[i..].find('>') {
                Some(e) => i + e + 1,
                None => {
                    out.push_str(&html[i..]);
                    break;
                }
            };
            out.push_str(&html[i..end]);
            i = end;
            last_tag = name.clone();
            if !closing && RAW.contains(&name.as_str()) {
                // Copy up to the matching closing tag as it is.
                let close = format!("</{name}");
                let lower = html[i..].to_ascii_lowercase();
                let stop = lower.find(&close).map_or(b.len(), |e| i + e);
                out.push_str(&html[i..stop]);
                i = stop;
            }
            continue;
        }
        // Text up to the next tag.
        let next = html[i..].find('<').map_or(b.len(), |e| i + e);
        let text = &html[i..next];
        if text.trim().is_empty() {
            let next_name = if next < b.len() {
                let closing = html[next + 1..].starts_with('/');
                tag_name(&html[next + 1 + closing as usize..])
            } else {
                String::new()
            };
            let silent = SILENT.contains(&last_tag.as_str())
                || SILENT.contains(&next_name.as_str())
                || next == b.len()
                || (html[next..].starts_with("<!--") && last_tag.is_empty());
            if !silent && !text.is_empty() {
                out.push(if text.contains('\n') { '\n' } else { ' ' });
            }
        } else {
            let mut ws = false;
            for c in text.chars() {
                if c.is_ascii_whitespace() {
                    ws = true;
                } else {
                    if ws {
                        out.push(' ');
                        ws = false;
                    }
                    out.push(c);
                }
            }
            if ws {
                out.push(' ');
            }
            // Leading whitespace of the run was dropped above only when it
            // preceded the first character: keep one.
        }
        i = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_markers_pre_and_inline_spaces() {
        let html = "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n<title>T</title>\n</head>\n<body>\n<div id=\"root\"><!--k:s1--><p>a  <b>b</b>\n  <i>c</i></p><!-- note --><!--krate-catch:--><!-- --><pre>  x\n  y</pre><textarea>\n t</textarea></div>\n<script type=\"module\" src=\"/a.js\"></script>\n</body>\n</html>\n";
        let out = minify(html);
        assert_eq!(
            out,
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\"><title>T</title></head><body><div id=\"root\"><!--k:s1--><p>a <b>b</b>\n<i>c</i></p><!--krate-catch:--><!-- --><pre>  x\n  y</pre><textarea>\n t</textarea></div><script type=\"module\" src=\"/a.js\"></script></body></html>"
        );
    }
}
