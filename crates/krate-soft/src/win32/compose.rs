//! What an input method of Windows says about a composition, without calling it.

use std::ops::Range;

use krate_doc::Around;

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

/// The size of `RECONVERTSTRING`: eight numbers of 32 bits.
const HEADER: usize = 32;

/// `RECONVERTSTRING` and the text after it, as IMM wants them. Lengths count
/// UTF-16, places bytes. What is composed or converted is the selection, or
/// nothing at the caret when the input method only reads (`feed`).
pub fn reconversion(around: &Around, feed: bool) -> Vec<u8> {
    let units = |to: usize| around.text[..to].encode_utf16().count() as u32;
    let all = units(around.text.len());
    let start = units(around.selected.start);
    let length = if feed {
        0
    } else {
        units(around.selected.end) - start
    };
    let size = HEADER + (all as usize + 1) * 2;
    let header = [
        size as u32,
        0,
        all,
        HEADER as u32,
        length,
        start * 2,
        length,
        start * 2,
    ];
    let mut out: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
    out.extend(around.text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    out
}

/// The bytes of `text` that an input method chose to convert again.
pub fn chosen(text: &str, offset: u32, length: u32) -> Range<usize> {
    let start = offset as usize / 2;
    byte_at(text, start)..byte_at(text, start.saturating_add(length as usize))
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

    #[test]
    fn what_is_converted_again() {
        let around = Around {
            text: "a\u{1f600}\u{6f22}b".into(),
            selected: 5..8,
        };
        let made = reconversion(&around, false);
        let header: Vec<u32> = made[..32]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        assert_eq!(header, [44, 0, 5, 32, 1, 6, 1, 6]);
        assert_eq!(made.len(), 44);
        assert_eq!(&made[32 + 6..32 + 8], &0x6f22_u16.to_le_bytes());
        assert_eq!(reconversion(&around, true)[16..20], 0_u32.to_le_bytes());
        assert_eq!(chosen(&around.text, 6, 1), 5..8);
        assert_eq!(chosen(&around.text, 2, 3), 1..8);
    }
}
