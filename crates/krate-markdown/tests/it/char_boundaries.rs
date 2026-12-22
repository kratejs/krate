//! Multi-byte text never splits a character: Markdown, MDX, front matter
//! and entity decoding run on generated documents that put syntax next to
//! two-, three- and four-byte characters at every offset.

use krate_markdown::{Config, NoHost, compile, escape, frontmatter, render, slugify};

/// Deterministic xorshift, so a failure reproduces.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize
    }
}

const PIECES: &[&str] = &[
    "## ",
    "# ",
    "\n",
    "\n\n",
    "&",
    "&amp;",
    "&#x2026;",
    "&#8230;",
    "&q",
    ";",
    "\u{2026}",
    "\u{e9}",
    "\u{1f600}",
    "\u{4e2d}",
    "Q&A section\u{2026} and more",
    "**",
    "*",
    "_",
    "`",
    "```",
    "```js\n",
    "~~~",
    "[",
    "](",
    ")",
    "![",
    "<",
    ">",
    "</",
    "/>",
    "<Code title=\"t\" lang=\"js\">",
    "</Code>",
    "{",
    "}",
    "|",
    " | ",
    "|---|",
    "- ",
    "1. ",
    "> ",
    "---\n",
    "title: ",
    "\"",
    "'",
    "\\",
    "#",
    "{#id}",
    "<!--",
    "-->",
    "http://a.b/\u{e9}",
    "  ",
    "\t",
    "[^1]",
    "[^1]: ",
    "$",
    "$$",
    ":::",
    "import X from './x'\n",
    "export const a = 1\n",
    "\r\n",
];

fn doc(rng: &mut Rng) -> String {
    let n = 1 + rng.next() % 24;
    (0..n).map(|_| PIECES[rng.next() % PIECES.len()]).collect()
}

#[test]
fn generated_documents_never_split_a_character() {
    let cfg = Config::default();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..4000 {
        let src = doc(&mut rng);
        let _ = escape::unescape_html(&src);
        let _ = slugify(&src);
        let _ = frontmatter::parse(&src);
        let _ = render(&src, &cfg, &NoHost);
        let _ = compile(&src, &cfg, &NoHost, false);
        let _ = compile(&src, &cfg, &NoHost, true);
    }
}

#[test]
fn entities_cut_at_any_offset_decode() {
    let text = "Q&A section\u{2026} and more &\u{1f600}\u{1f600}\u{1f600}\u{1f600}; &amp\u{e9}";
    for (i, _) in text.char_indices() {
        let _ = escape::unescape_html(&text[i..]);
    }
    assert_eq!(
        escape::unescape_html("Q&A section\u{2026} and more"),
        "Q&A section\u{2026} and more"
    );
    assert_eq!(
        escape::unescape_html("a &amp; b &#x2026;"),
        "a & b \u{2026}"
    );
}

#[test]
fn a_heading_with_an_ampersand_before_multibyte_text_renders() {
    let out = render(
        "## Q&A section\u{2026} and more\n",
        &Config::default(),
        &NoHost,
    );
    assert!(
        out.html.contains("section\u{2026} and more"),
        "{}",
        out.html
    );
}
