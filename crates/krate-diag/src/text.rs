//! Text measured in terminal columns.

use unicode_width::UnicodeWidthChar as _;

pub fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

pub fn width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// The text without control characters, cut to `max` columns with "...".
pub fn cut(text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    if width(&clean) <= max {
        return clean;
    }
    let dots = max.min(3);
    let mut out = String::new();
    let mut used = 0;
    for c in clean.chars() {
        used += char_width(c);
        if used > max - dots {
            break;
        }
        out.push(c);
    }
    out + &".".repeat(dots)
}

/// Like [`cut`], leaving out the middle: the ends of a path say most.
pub fn cut_middle(text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    if width(&clean) <= max {
        return clean;
    }
    if max < 8 {
        return cut(&clean, max);
    }
    let room = max - 3;
    let (mut tail, mut used) = (Vec::new(), 0);
    // The file name counts for more than the folders before it.
    for c in clean.chars().rev() {
        used += char_width(c);
        if used > room * 2 / 3 {
            break;
        }
        tail.push(c);
    }
    let tail: String = tail.into_iter().rev().collect();
    let mut head = String::new();
    let mut used = width(&tail);
    for c in clean.chars() {
        used += char_width(c);
        if used > room {
            break;
        }
        head.push(c);
    }
    format!("{head}...{tail}")
}

/// Words in lines of at most `max` columns; line ends in the text stay.
pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        let mut used = 0;
        for word in line.split(' ') {
            let w = width(word);
            if used > 0 && used + 1 + w > max {
                out.push(std::mem::take(&mut row));
                used = 0;
            }
            if used > 0 {
                row.push(' ');
                used += 1;
            }
            row.push_str(word);
            used += w;
        }
        out.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_text_is_cut_by_columns() {
        assert_eq!(
            cut("\u{65e5}\u{672c}\u{8a9e}\u{8a9e}", 7),
            "\u{65e5}\u{672c}..."
        );
        assert_eq!(cut("a\x1b[2Jb\tc", 80), "a[2Jbc");
        assert_eq!(
            cut_middle("src/components/very/deep/folder/Navigation.tsx", 28),
            "src/compo...r/Navigation.tsx"
        );
        for max in 0..60 {
            for t in ["src/a/\u{65e5}\u{672c}\u{8a9e}/b/c/d.tsx", "plain"] {
                assert!(width(&cut(t, max)) <= max && width(&cut_middle(t, max)) <= max);
            }
        }
    }

    #[test]
    fn words_wrap() {
        assert_eq!(wrap("one two three\nfour", 8), ["one two", "three", "four"]);
        assert_eq!(wrap("averylongword b", 4), ["averylongword", "b"]);
    }
}
