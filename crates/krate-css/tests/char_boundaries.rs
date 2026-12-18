//! Multi-byte text never splits a character: the CSS passes and the
//! Tailwind candidate scanner run on generated input that puts syntax next
//! to two-, three- and four-byte characters at every offset.

use krate_css::tailwind::scanner::{candidate_tokens, split_candidate};
use krate_css::*;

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
    "a",
    ".b",
    "{",
    "}",
    ";",
    ":",
    "color:",
    "red",
    "@media",
    "@import",
    " url(",
    ")",
    "\"",
    "'",
    "/*",
    "*/",
    "\\",
    "\n",
    " ",
    "@tailwind base;",
    "@apply",
    "@theme",
    "--x:",
    "var(--x)",
    "@layer",
    "@supports",
    "\u{e9}",
    "\u{2026}",
    "\u{1f600}",
    "\u{4e2d}",
    "content:\"\u{2026}\"",
    ".\u{e9}t\u{e9}",
    "[",
    "]",
    "=",
    ",",
    "(",
    "!important",
    "@keyframes k",
    "from",
    "to",
    "%",
    "#",
    "&",
    ">",
    "+",
    "~",
    "hover:bg-red-500",
    "w-[1\u{2026}2]",
    "text-[\u{e9}]",
    "@source",
    "@utility",
    "@custom-variant",
    "@reference",
    "@property --p",
];

fn sheet(rng: &mut Rng) -> String {
    let n = 1 + rng.next() % 32;
    (0..n).map(|_| PIECES[rng.next() % PIECES.len()]).collect()
}

#[test]
fn generated_stylesheets_never_split_a_character() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut tw = TailwindGenerator::new();
    for _ in 0..3000 {
        let css = sheet(&mut rng);
        let _ = minify(&css);
        let _ = split_css_rules(&css);
        let _ = remove_duplicate_declarations(&css);
        let _ = rewrite_urls(&css, |u| Some(format!("/x/{u}")));
        let _ = check_syntax(&css);
        let _ = balance(&css);
        let _ = hoist_imports(&css);
        let _ = process_module("/p/a.module.css", &css);
        let _ = strip_tailwind_directives(&css);
        let _ = escape_class(&css);
        let _ = parse_at_theme(&css);
        let _ = split_parts(&css);
        let _ = remove_at_rule_block(&css, "@media");
        let _ = unwrap_at_rule_block(&css, "@layer");
        let _ = tailwind_directive_use(&css);
        let _ = absolutize_source_paths(&css, "/p");
        let _ = with_properties_fallback(&css);
        let _ = tw.expand_apply(&css);
        for tok in candidate_tokens(&css) {
            let _ = split_candidate(&tok);
            let _ = tw.generate([tok.as_str()]);
        }
    }
}
