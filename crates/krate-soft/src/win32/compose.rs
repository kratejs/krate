//! What an input method of Windows says about a composition, without calling it.

/// A place in UTF-16 as one in the bytes of the text. One in the middle of a
/// character is its start.
fn byte_at(text: &str, unit: usize) -> usize {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > unit {
            return at;
        }
    }
    text.len()
}

/// The clause that is being converted (`ATTR_TARGET_CONVERTED` and
/// `ATTR_TARGET_NOTCONVERTED`).
const TARGET: [u8; 2] = [1, 3];

/// The text of a composition, and what of it to mark: the clause the user works on,
/// or else where the caret is.
pub fn preedit(units: &[u16], clauses: &[u8], caret: usize) -> (String, Option<(usize, usize)>) {
    let text = String::from_utf16_lossy(units);
    if text.is_empty() {
        return (text, None);
    }
    let is_target = |a: &u8| TARGET.contains(a);
    let marked = clauses.iter().position(is_target).map(|start| {
        let rest = clauses[start..].iter();
        (start, start + rest.take_while(|a| is_target(a)).count())
    });
    let (start, end) = marked.unwrap_or((caret, caret));
    let marked = (byte_at(&text, start), byte_at(&text, end));
    (text, Some(marked))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn places_in_a_composition() {
        // A character of two bytes and one of two units.
        let text = "a\u{e9}\u{1f600}b";
        for (unit, byte) in [(0, 0), (1, 1), (2, 3), (3, 3), (4, 7), (5, 8), (99, 8)] {
            assert_eq!(byte_at(text, unit), byte, "{unit}");
        }
    }

    #[test]
    fn what_is_marked() {
        let kana = units("\u{304b}\u{306a}\u{3067}");
        let text = String::from_utf16_lossy(&kana);
        // While it is typed the caret counts, and then the clause.
        assert_eq!(preedit(&kana, &[0, 0, 0], 3), (text.clone(), Some((9, 9))));
        assert_eq!(preedit(&kana, &[], 1), (text.clone(), Some((3, 3))));
        assert_eq!(preedit(&kana, &[2, 1, 1], 0), (text, Some((3, 9))));
        assert_eq!(preedit(&[], &[], 0), (String::new(), None));
    }
}
