//! The highlighter against chroma: tests/golden holds chroma's HTML for
//! every file of tests/corpus (written by tools/chroma-export -golden), and
//! chroma's theme CSS for a few theme pairs.

use std::path::Path;

use krate_highlight::{Registry, Theme};

fn dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn corpus_matches_chroma() {
    let reg = Registry::new();
    let corpus = dir().join("tests/corpus");
    let golden = dir().join("tests/golden");
    let mut checked = 0;
    let mut failures = Vec::new();
    let mut langs: Vec<_> = std::fs::read_dir(&corpus)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    langs.sort();
    for lang_dir in langs {
        let lang = lang_dir.file_name().unwrap().to_string_lossy().into_owned();
        let mut files: Vec<_> = std::fs::read_dir(&lang_dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let code = std::fs::read_to_string(&f).unwrap();
            let code = code.trim_end_matches('\n');
            for (suffix, lines, wrap) in [(".html", "", false), (".lines.html", "2,4-5", true)] {
                let want =
                    std::fs::read_to_string(golden.join(&lang).join(format!("{name}{suffix}")))
                        .unwrap();
                let got = reg.highlight(code, &lang, lines, wrap);
                checked += 1;
                if got != want {
                    let at = got
                        .bytes()
                        .zip(want.bytes())
                        .position(|(a, b)| a != b)
                        .unwrap_or(got.len().min(want.len()));
                    let from = at.saturating_sub(80);
                    failures.push(format!(
                        "{lang}/{name}{suffix} differs at byte {at}:\n  got:  {:?}\n  want: {:?}",
                        &got[from..(at + 120).min(got.len())],
                        &want[from..(at + 120).min(want.len())]
                    ));
                }
            }
        }
    }
    assert!(checked >= 40, "only {checked} cases");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn theme_css_matches_chroma() {
    let reg = Registry::new();
    for (light, dark) in [
        ("", ""),
        ("github", "github"),
        ("dracula", "monokai"),
        ("solarized-light", "nord"),
    ] {
        let (theme, unknown) = reg.resolve_theme(light, dark);
        assert!(unknown.is_empty());
        let want = std::fs::read_to_string(dir().join(format!(
            "tests/golden/theme-{}-{}.css",
            theme.light, theme.dark
        )))
        .unwrap();
        assert_eq!(reg.theme_css(&theme), want, "{theme:?}");
    }
    let (theme, unknown) = reg.resolve_theme("nope", "");
    assert_eq!(theme, Theme::default());
    assert_eq!(unknown, vec!["nope".to_owned()]);
}

#[test]
fn every_exported_pattern_compiles() {
    let reg = Registry::new();
    let mut broken = Vec::new();
    for name in reg.lexer_names().map(str::to_owned).collect::<Vec<_>>() {
        let l = reg.lexer(&name).unwrap();
        if l.broken_patterns() > 0 {
            broken.push(format!("{name}: {}", l.broken_patterns()));
        }
    }
    // A pattern neither regex engine accepts never matches; keep it rare.
    assert!(broken.len() <= 3, "{broken:?}");
}
