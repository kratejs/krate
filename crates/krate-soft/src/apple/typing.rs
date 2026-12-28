//! What a key means after the input method and the key bindings of the system had
//! it.

use std::ops::Range;

use krate_doc::{Around, KeyPress};

/// What AppKit asked of the text field while it handled a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Insert(String),
    /// Text that is being composed, with what is selected in it, in bytes. An
    /// empty one ends the composition.
    Mark(String, Option<(usize, usize)>),
    /// A command such as `moveWordLeft:`.
    Command(String),
    /// What comes next takes the place of these bytes of the text about the caret.
    Select(Range<usize>),
}

/// What the renderer is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    Press(KeyPress),
    Commands(Vec<String>),
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Select(Range<usize>),
}

/// `composing` says whether there was a composition before the key, and `heard`
/// whether the page had the key already.
pub fn told(mut press: KeyPress, acts: Vec<Act>, composing: bool, heard: bool) -> Vec<Told> {
    // A replacement, as of an accent, is not typed by the key that chose it.
    let marks = acts
        .iter()
        .any(|a| matches!(a, Act::Mark(..) | Act::Select(_)));
    if composing || marks || heard {
        let mut out = Vec::new();
        if !heard {
            // The key is that of the input method. The page sees no more of it.
            press.key = "Process".into();
            press.commands = Some(Vec::new());
            out.push(Told::Press(press));
        }
        out.extend(acts.into_iter().map(|act| match act {
            Act::Insert(text) => Told::Commit(text),
            Act::Mark(text, at) => Told::Preedit(text, at),
            Act::Command(name) => Told::Commands(vec![name]),
            Act::Select(range) => Told::Select(range),
        }));
        return out;
    }
    let (mut text, mut commands) = (String::new(), Vec::new());
    for act in acts {
        match act {
            Act::Insert(more) => text.push_str(&more),
            Act::Command(name) => commands.push(name),
            Act::Mark(..) | Act::Select(_) => {}
        }
    }
    if text.is_empty() {
        press.commands = Some(commands);
        return vec![Told::Press(press)];
    }
    // The text field types the key itself, after the page had its say.
    press.key = text;
    vec![Told::Press(press)]
}

/// A range in UTF-16, as AppKit counts, in bytes of the text.
pub fn bytes(text: &str, start: usize, length: usize) -> Option<(usize, usize)> {
    let at = |units: usize| {
        let mut left = units;
        for (n, c) in text.char_indices() {
            if left == 0 {
                return Some(n);
            }
            left = left.checked_sub(c.len_utf16())?;
        }
        (left == 0).then_some(text.len())
    };
    Some((at(start)?, at(start.checked_add(length)?)?))
}

// AppKit reads one text: what was told about the caret, with what is composed in
// the place of what was selected. Its ranges count UTF-16.

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The text about the caret, as it reads now.
pub fn document(around: &Around, marked: &str) -> String {
    let (before, rest) = around.text.split_at(around.selected.start);
    if marked.is_empty() {
        return around.text.clone();
    }
    format!("{before}{marked}{}", &rest[around.selected.len()..])
}

/// Where what is composed begins, or the selection.
pub fn origin(around: Option<&Around>) -> usize {
    around.map_or(0, |a| units(&a.text[..a.selected.start]))
}

/// The selection, as start and length. `within` is that of the composed text.
pub fn selected(around: Option<&Around>, marked: &str, within: (usize, usize)) -> (usize, usize) {
    let start = origin(around);
    if marked.is_empty() {
        let length = around.map_or(0, |a| units(&a.text[a.selected.clone()]));
        return (start, length);
    }
    let at = |byte: usize| units(marked.get(..byte).unwrap_or(marked));
    (start + at(within.0), at(within.1) - at(within.0))
}

/// The part of `text` in a range that may reach past its end, and the range it is.
pub fn substring(text: &str, start: usize, length: usize) -> (String, usize, usize) {
    let all: Vec<u16> = text.encode_utf16().collect();
    let start = start.min(all.len());
    let end = start.saturating_add(length).min(all.len());
    let part = String::from_utf16_lossy(&all[start..end]);
    (part, start, end - start)
}

/// The bytes to select so that an insertion replaces a range. `None` when the
/// range is what is selected, or is not in the text.
pub fn replaced(around: &Around, start: usize, length: usize) -> Option<Range<usize>> {
    let (from, to) = bytes(&around.text, start, length)?;
    ((from..to) != around.selected).then_some(from..to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> KeyPress {
        KeyPress {
            key: name.into(),
            code: "KeyA",
            ..KeyPress::default()
        }
    }

    fn command(name: &str) -> Act {
        Act::Command(name.into())
    }

    #[test]
    fn a_letter_is_typed_by_its_key() {
        let got = told(key("a"), vec![Act::Insert("a".into())], false, false);
        assert_eq!(got, [Told::Press(key("a"))]);
        let left = told(
            key("ArrowLeft"),
            vec![command("moveWordLeft:")],
            false,
            false,
        );
        let mut want = key("ArrowLeft");
        want.commands = Some(vec!["moveWordLeft:".into()]);
        assert_eq!(left, [Told::Press(want)]);
        // The system does nothing with it, and so does the field.
        let mut none = key("F5");
        none.commands = Some(Vec::new());
        assert_eq!(
            told(key("F5"), Vec::new(), false, false),
            [Told::Press(none)]
        );
    }

    #[test]
    fn an_input_method_has_the_key_for_itself() {
        let mark = Act::Mark("\u{304b}".into(), Some((3, 3)));
        let mut process = key("Process");
        process.commands = Some(Vec::new());
        let got = told(key("k"), vec![mark], false, false);
        assert_eq!(
            got,
            [
                Told::Press(process.clone()),
                Told::Preedit("\u{304b}".into(), Some((3, 3)))
            ]
        );
        let end = vec![Act::Insert("\u{8a9e}".into())];
        let got = told(key("Enter"), end, true, false);
        assert_eq!(got, [Told::Press(process), Told::Commit("\u{8a9e}".into())]);
    }

    #[test]
    fn a_page_hears_a_key_once() {
        let got = told(
            key("ArrowLeft"),
            vec![command("moveToLeftEndOfLine:")],
            false,
            true,
        );
        assert_eq!(got, [Told::Commands(vec!["moveToLeftEndOfLine:".into()])]);
        assert!(told(key("k"), Vec::new(), false, true).is_empty());
    }

    #[test]
    fn ranges_are_counted_in_bytes() {
        // Two units each, and three and four bytes.
        let text = "a\u{304b}\u{1f600}b";
        assert_eq!(bytes(text, 0, 1), Some((0, 1)));
        assert_eq!(bytes(text, 1, 1), Some((1, 4)));
        assert_eq!(bytes(text, 2, 2), Some((4, 8)));
        assert_eq!(bytes(text, 5, 0), Some((9, 9)));
        assert_eq!(bytes(text, 3, 0), None, "inside of a character");
        assert_eq!(bytes(text, 9, 0), None);
        assert_eq!(bytes("", 0, 0), Some((0, 0)));
    }

    #[test]
    fn appkit_reads_the_text_about_the_caret() {
        // A character of two units before the caret.
        let around = Around {
            text: "\u{1f600} cafe".into(),
            selected: 9..9,
        };
        assert_eq!(selected(Some(&around), "", (0, 0)), (7, 0));
        // The accent chosen for the letter before the caret.
        assert_eq!(replaced(&around, 6, 1), Some(8..9));
        assert_eq!(replaced(&around, 7, 0), None);
        assert_eq!(replaced(&around, 40, 1), None);
        let chosen = vec![Act::Select(8..9), Act::Insert("\u{e9}".into())];
        let got = told(key("2"), chosen, false, false);
        assert_eq!(got[1..], [Told::Select(8..9), Told::Commit("\u{e9}".into())]);
        // While something is composed it stands where the selection was.
        assert_eq!(document(&around, "\u{304b}"), "\u{1f600} cafe\u{304b}");
        assert_eq!(selected(Some(&around), "\u{304b}", (3, 3)), (8, 0));
        assert_eq!(substring("\u{1f600} ca", 3, 99), ("ca".into(), 3, 2));
        assert_eq!(selected(None, "", (0, 0)), (0, 0));
    }
}
