//! What a key means after the input method and the key bindings of the system had
//! it.

use krate_doc::KeyPress;

/// What AppKit asked of the text field while it handled a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Insert(String),
    /// Text that is being composed, with what is selected in it, in bytes. An
    /// empty one ends the composition.
    Mark(String, Option<(usize, usize)>),
    /// A command such as `moveWordLeft:`.
    Command(String),
}

/// What the renderer is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    Press(KeyPress),
    Commands(Vec<String>),
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
}

/// `composing` says whether there was a composition before the key, and `heard`
/// whether the page had the key already.
pub fn told(mut press: KeyPress, acts: Vec<Act>, composing: bool, heard: bool) -> Vec<Told> {
    let marks = acts.iter().any(|a| matches!(a, Act::Mark(..)));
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
        }));
        return out;
    }
    let (mut text, mut commands) = (String::new(), Vec::new());
    for act in acts {
        match act {
            Act::Insert(more) => text.push_str(&more),
            Act::Command(name) => commands.push(name),
            Act::Mark(..) => {}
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
}
