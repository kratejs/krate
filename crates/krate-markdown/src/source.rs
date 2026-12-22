//! A document's Markdown as text for a reader outside the site: without
//! its MDX imports and exports, and with links the caller rewrites.

use crate::mdx::{Fence, scan_esm};

/// The Markdown `body` (after the frontmatter) without the `import` and
/// `export` statements outside code. `link` gets the destination of every
/// link and image (true) and returns its replacement, or None to keep it.
/// Component tags, code and everything else stay as written; line endings
/// become `\n`.
pub fn portable(body: &str, link: &mut dyn FnMut(&str, bool) -> Option<String>) -> String {
    let body = body.replace("\r\n", "\n");
    let lines: Vec<&str> = body.split('\n').collect();
    let mut out = String::with_capacity(body.len());
    let mut text = String::new();
    let mut fence = Fence::default();
    let mut i = 0;
    while i < lines.len() {
        if fence.feed(lines[i]) {
            links(&std::mem::take(&mut text), link, &mut out);
            out.push_str(lines[i]);
            out.push('\n');
        } else if let Some((_, next)) = scan_esm(&lines, i) {
            // With the blank line after it, so no gap is left.
            i = next + usize::from(lines.get(next).is_some_and(|l| l.trim().is_empty()));
            continue;
        } else {
            text.push_str(lines[i]);
            text.push('\n');
        }
        i += 1;
    }
    links(&text, link, &mut out);
    out.trim_matches('\n').to_owned() + "\n"
}

/// Copies `text` (no code fences in it) with its link destinations
/// replaced.
fn links(text: &str, link: &mut dyn FnMut(&str, bool) -> Option<String>, out: &mut String) {
    let b = text.as_bytes();
    // Open brackets: where they are, and whether an image starts there.
    let mut open: Vec<(usize, bool)> = Vec::new();
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'`' => {
                let run = b[i..].iter().take_while(|c| **c == b'`').count();
                i += code_span(&text[i..], run).unwrap_or(run);
                continue;
            }
            b'\n' if b.get(i + 1) == Some(&b'\n') => open.clear(),
            b'[' => open.push((i, i > 0 && b[i - 1] == b'!')),
            b']' => {
                let Some((start, image)) = open.pop() else {
                    i += 1;
                    continue;
                };
                let line = text[..start].rfind('\n').map_or(0, |n| n + 1);
                let at = match b.get(i + 1) {
                    Some(b'(') => i + 2,
                    // `[id]: destination`, but not a footnote's text.
                    Some(b':')
                        if text[line..start].trim().is_empty()
                            && start - line <= 3
                            && b.get(start + 1) != Some(&b'^') =>
                    {
                        i + 2
                    }
                    _ => {
                        i += 1;
                        continue;
                    }
                };
                if let Some((from, to)) = destination(text, at) {
                    if let Some(new) = link(&text[from..to], image) {
                        out.push_str(&text[copied..from]);
                        out.push_str(&new);
                        copied = to;
                    }
                    i = to;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
}

/// The length of the code span that starts `text` with `run` backticks;
/// None when it does not close in its paragraph.
fn code_span(text: &str, run: usize) -> Option<usize> {
    let end = text.find("\n\n").unwrap_or(text.len());
    let b = &text.as_bytes()[..end];
    let mut i = run;
    while i < b.len() {
        let n = b[i..].iter().take_while(|c| **c == b'`').count();
        if n == run {
            return Some(i + n);
        }
        i += n.max(1);
    }
    None
}

/// The range of a link destination at or after `at`.
fn destination(text: &str, at: usize) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    let mut from = at;
    while b.get(from).is_some_and(|c| matches!(c, b' ' | b'\t')) {
        from += 1;
    }
    if b.get(from) == Some(&b'<') {
        let end = text[from..].find(['>', '\n'])? + from;
        return (b[end] == b'>').then_some((from + 1, end));
    }
    let (mut to, mut depth) = (from, 0usize);
    while let Some(c) = b.get(to) {
        match c {
            b'\\' => to += 1,
            b'(' => depth += 1,
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            c if c.is_ascii_whitespace() => break,
            _ => {}
        }
        to += 1;
    }
    let to = to.min(b.len());
    (to > from).then_some((from, to))
}

#[cfg(test)]
mod tests {
    use super::portable;

    fn mark(body: &str) -> String {
        portable(body, &mut |d, image| {
            Some(format!("{}{d}", if image { "IMG:" } else { "URL:" }))
        })
    }

    #[test]
    fn links_and_images_are_rewritten_and_code_is_not() {
        for (from, want) in [
            ("[a](b)", "[a](URL:b)"),
            ("[a](<b c> 'title')", "[a](<URL:b c> 'title')"),
            ("![a](b.png \"t\")", "![a](IMG:b.png \"t\")"),
            ("[![a](b.png)](c(d)e)", "[![a](IMG:b.png)](URL:c(d)e)"),
            ("[id]: ../x \"t\"", "[id]: URL:../x \"t\""),
            ("[^1]: a note", "[^1]: a note"),
            (
                "`[a](b)` ``x ` [a](b)`` [a](b)",
                "`[a](b)` ``x ` [a](b)`` [a](URL:b)",
            ),
            ("a ` b [a](b)", "a ` b [a](URL:b)"),
            (r"\[a](b) [a]\(b)", r"\[a](b) [a]\(b)"),
            ("- [ ] todo (x)", "- [ ] todo (x)"),
            (
                "<Card href=\"./x\">[a](b)</Card>",
                "<Card href=\"./x\">[a](URL:b)</Card>",
            ),
            (
                "```md\n[a](b)\n```\n[a](b)",
                "```md\n[a](b)\n```\n[a](URL:b)",
            ),
            (
                "za\u{17c}\u{f3}\u{142}\u{107} [a](b)",
                "za\u{17c}\u{f3}\u{142}\u{107} [a](URL:b)",
            ),
        ] {
            assert_eq!(mark(from), format!("{want}\n"), "{from}");
        }
    }

    #[test]
    fn imports_and_exports_go_outside_code_only() {
        let body = "import { A } from './a';\nimport B from 'b';\n\nexport const x = {\n  y: 1,\n};\n\n# T\r\n\r\n<A x={1}>\n\ntext\n\n</A>\n\n```js\nimport c from 'c';\n\nexport default c;\n```\n\nimport is a word here.\n";
        assert_eq!(
            portable(body, &mut |_, _| None),
            "# T\n\n<A x={1}>\n\ntext\n\n</A>\n\n```js\nimport c from 'c';\n\nexport default c;\n```\n\nimport is a word here.\n"
        );
    }
}
