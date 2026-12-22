//! The progress tree as lines of text: a function of what is going on, the
//! terminal's size and its character set.

use krate_diag::progress::View;
use unicode_width::UnicodeWidthChar as _;

#[derive(Clone, Copy, Debug)]
pub struct Style {
    /// Line drawing characters, or ASCII.
    pub unicode: bool,
    pub color: bool,
}

impl Style {
    /// The branch to a line: the last one below its parent, or not.
    fn branch(self, last: bool) -> &'static str {
        match (self.unicode, last) {
            (true, false) => "\u{251c}\u{2500} ",
            (true, true) => "\u{2514}\u{2500} ",
            (false, false) => "|- ",
            (false, true) => "`- ",
        }
    }

    /// What stands under a branch.
    fn trunk(self, last: bool) -> &'static str {
        match (self.unicode, last) {
            (_, true) => "   ",
            (true, false) => "\u{2502}  ",
            (false, false) => "|  ",
        }
    }

    fn paint(self, code: &str, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
}

const DIM: &str = "90";
const COUNT: &str = "36";
const INDENT: &str = "  ";

/// The lines of the tree, none wider than `cols` and no more than `rows`.
pub fn render(root: &View, cols: usize, rows: usize, style: Style) -> Vec<String> {
    // The last column and row stay empty: a character there would wrap or
    // scroll on some terminals.
    let width = cols.saturating_sub(1).max(1);
    let height = rows.saturating_sub(1).max(1);
    let mut head = View {
        name: root.name.clone(),
        ..Default::default()
    };
    let mut lines = vec![{
        let count = counter(root);
        let used = INDENT.len() + count.len() + usize::from(!count.is_empty());
        let gap = if count.is_empty() { "" } else { " " };
        let name = cut(&std::mem::take(&mut head.name), width.saturating_sub(used));
        if used > width {
            cut(&format!("{INDENT}{count}"), width)
        } else {
            format!("{INDENT}{}{gap}{name}", style.paint(COUNT, &count))
        }
    }];
    let phases = &root.children;
    let longest = phases.iter().map(|p| p.children.len()).max().unwrap_or(0);
    let lines_of = |limit: usize| {
        let items: usize = phases.iter().map(|p| p.children.len().min(limit)).sum();
        1 + phases.len() + items
    };
    // Items give way first, the longest lists before the others.
    let limit = (0..=longest).rev().find(|l| lines_of(*l) <= height);
    let shown = match limit {
        Some(_) => phases.len(),
        None => height.saturating_sub(2),
    };
    let row = |prefix: &str, node: &View| line(prefix, node, width, style);
    for (i, p) in phases.iter().take(shown).enumerate() {
        let last = i + 1 == phases.len();
        lines.push(row(&format!("{INDENT}{}", style.branch(last)), p));
        let limit = limit.unwrap_or(0);
        let trunk = format!("{INDENT}{}", style.trunk(last));
        let fits = p.children.len() <= limit;
        let items = if fits {
            p.children.len()
        } else {
            limit.saturating_sub(1)
        };
        for (j, item) in p.children.iter().take(items).enumerate() {
            let last = fits && j + 1 == items;
            lines.push(row(&format!("{trunk}{}", style.branch(last)), item));
        }
        if !fits && limit > 0 {
            let more = more(p.children.len() - items);
            lines.push(row(&format!("{trunk}{}", style.branch(true)), &more));
        }
    }
    if shown < phases.len() && height > 1 {
        let more = more(phases.len() - shown);
        lines.push(row(&format!("{INDENT}{}", style.branch(true)), &more));
    }
    lines
}

fn more(n: usize) -> View {
    View {
        name: format!("... {n} more"),
        ..Default::default()
    }
}

/// "[3/12]", or nothing for a node without a known total.
fn counter(v: &View) -> String {
    match v.total {
        0 => String::new(),
        total => format!("[{}/{total}]", v.done),
    }
}

/// A node after its branches. A long name gives way to the count.
fn line(prefix: &str, node: &View, width: usize, style: Style) -> String {
    let at = width_of(prefix);
    if at >= width {
        return style.paint(DIM, &cut(prefix, width));
    }
    let count = counter(node);
    let count = if at + count.len() + 1 < width {
        count
    } else {
        String::new()
    };
    let gap = usize::from(!count.is_empty());
    let name = cut(&node.name, width - at - count.len() - gap);
    format!(
        "{}{name}{}{}",
        style.paint(DIM, prefix),
        " ".repeat(gap),
        style.paint(COUNT, &count)
    )
}

fn width_of(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// The text without control characters, cut to `width` columns.
fn cut(text: &str, width: usize) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    if width_of(&clean) <= width {
        return clean;
    }
    let dots = ".".repeat(width.min(3));
    let room = width - dots.len();
    let mut out = String::new();
    let mut used = 0;
    for c in clean.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > room {
            break;
        }
        used += w;
        out.push(c);
    }
    out + &dots
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Style = Style {
        unicode: true,
        color: false,
    };

    fn node(name: &str, done: usize, total: usize, children: Vec<View>) -> View {
        View {
            name: name.into(),
            done,
            total,
            children,
        }
    }

    fn build() -> View {
        let item = |n: &str| node(n, 0, 0, vec![]);
        node(
            "build",
            212,
            318,
            vec![
                node(
                    "pages",
                    96,
                    143,
                    vec![item("/docs/cli/"), item("/docs/features/api-routes/")],
                ),
                node("client bundle", 0, 0, vec![]),
                node("images", 12, 40, vec![item("hero.png 1280w")]),
            ],
        )
    }

    #[test]
    fn branches_and_counts() {
        assert_eq!(
            render(&build(), 80, 24, PLAIN).join("\n"),
            "  [212/318] build
  ├─ pages [96/143]
  │  ├─ /docs/cli/
  │  └─ /docs/features/api-routes/
  ├─ client bundle
  └─ images [12/40]
     └─ hero.png 1280w"
        );
        let ascii = Style {
            unicode: false,
            color: false,
        };
        let lines = render(&build(), 80, 24, ascii);
        assert!(lines.iter().all(|l| l.is_ascii()), "{lines:?}");
        assert_eq!(lines[1], "  |- pages [96/143]");
        assert_eq!(lines[3], "  |  `- /docs/features/api-routes/");
        assert_eq!(lines[6], "     `- hero.png 1280w");
        // Nothing known yet.
        assert_eq!(
            render(&node("build", 0, 0, vec![]), 80, 24, PLAIN),
            ["  build"]
        );
    }

    #[test]
    fn colour_adds_nothing_to_the_width() {
        let color = Style {
            unicode: true,
            color: true,
        };
        let strip = |s: &str| {
            let mut parts = s.split("\x1b[");
            let first = parts.next().unwrap_or("").to_owned();
            parts.fold(first, |a, p| a + p.split_once('m').map_or("", |x| x.1))
        };
        for cols in [200, 40, 12, 3] {
            let plain = render(&build(), cols, 24, PLAIN);
            let coloured = render(&build(), cols, 24, color);
            let stripped: Vec<String> = coloured.iter().map(|l| strip(l)).collect();
            assert_eq!(stripped, plain, "{cols}");
        }
    }

    #[test]
    fn lines_fit_the_width() {
        let wide = node(
            "build",
            3,
            1000,
            vec![node(
                "pages \u{65e5}\u{672c}\u{8a9e}\u{306e}\u{30da}\u{30fc}\u{30b8}",
                1,
                9,
                vec![
                    node(
                        "/\u{1f600}\u{1f600}\u{1f600}/caf\u{e9}/e\u{301}\u{301}/",
                        0,
                        0,
                        vec![],
                    ),
                    node("a\x1b[2Jb\tc\n/long/long/long/long/", 0, 0, vec![]),
                ],
            )],
        );
        for cols in 1..60 {
            for l in render(&wide, cols, 24, PLAIN) {
                assert!(width_of(&l) < cols.max(2), "{cols}: {l:?}");
                assert!(!l.contains(['\x1b', '\n', '\t']), "{l:?}");
            }
        }
        let lines = render(&wide, 24, 24, PLAIN);
        // Cut before a character of two columns, the count still there.
        assert_eq!(lines[1], "  \u{2514}\u{2500} pages \u{65e5}... [1/9]");
        let lines = render(&wide, 23, 24, PLAIN);
        assert_eq!(
            lines[2],
            "     \u{251c}\u{2500} /\u{1f600}\u{1f600}\u{1f600}/caf..."
        );
    }

    #[test]
    fn a_low_terminal_shows_what_is_left_out() {
        let items = |n: usize| {
            (0..n)
                .map(|i| node(&format!("i{i}"), 0, 0, vec![]))
                .collect()
        };
        let tree = node(
            "build",
            1,
            50,
            vec![
                node("pages", 1, 40, items(12)),
                node("images", 0, 10, items(2)),
            ],
        );
        for rows in 1..30 {
            let lines = render(&tree, 80, rows, PLAIN);
            assert!(
                lines.len() <= rows.saturating_sub(1).max(1),
                "{rows}: {lines:#?}"
            );
            // What is not shown is said.
            let shown = lines.iter().filter(|l| l.contains("\u{2500} i")).count();
            assert!(
                shown == 14 + 1 || rows < 18 || lines.len() == 17,
                "{rows}: {lines:#?}"
            );
        }
        assert_eq!(
            render(&tree, 80, 10, PLAIN)[1..],
            [
                "  \u{251c}\u{2500} pages [1/40]",
                "  \u{2502}  \u{251c}\u{2500} i0",
                "  \u{2502}  \u{251c}\u{2500} i1",
                "  \u{2502}  \u{251c}\u{2500} i2",
                "  \u{2502}  \u{2514}\u{2500} ... 9 more",
                "  \u{2514}\u{2500} images [0/10]",
                "     \u{251c}\u{2500} i0",
                "     \u{2514}\u{2500} i1",
            ]
        );
        assert_eq!(
            render(&tree, 80, 3, PLAIN),
            ["  [1/50] build", "  \u{2514}\u{2500} ... 2 more"]
        );
    }
}
