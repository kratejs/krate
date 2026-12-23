//! Where characters, words and sentences end in a text, as Chromium has it on Linux.
//! Positions are bytes.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn breaks_line(c: char) -> bool {
    c == '\n' || c == '\r'
}

/// The end of the character after `at`, with its marks.
pub fn next_char(text: &str, at: usize) -> usize {
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    cursor.next_boundary(text, 0).ok().flatten().unwrap_or(text.len())
}

/// The start of the character before `at`, with its marks.
pub fn previous_char(text: &str, at: usize) -> usize {
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

/// What Backspace deletes before `at`: an emoji with all its parts, but only the last
/// mark of a letter.
pub fn backspace(text: &str, at: usize) -> usize {
    let from = previous_char(text, at);
    let whole = &text[from..at];
    let mut chars = whole.chars();
    let Some(first) = chars.next() else {
        return from;
    };
    if chars.next().is_none() {
        return from;
    }
    let emoji = |c: char| {
        matches!(u32::from(c), 0x1f000..=0x1faff | 0x2190..=0x2bff | 0x20e3 | 0xfe0f | 0x200d | 0xe0020..=0xe007f)
    };
    let line = whole == "\r\n";
    if line || emoji(first) || whole.chars().any(|c| emoji(c) && c != '\u{200d}') {
        return from;
    }
    at - whole.chars().next_back().map_or(0, char::len_utf8)
}

fn is_mark(c: char) -> bool {
    !c.is_whitespace() && !in_word(c) && c != '\u{fffc}'
}

/// The next place after `at` a word ends.
pub fn next_word(text: &str, at: usize) -> usize {
    let mut end = segment_start(text, at);
    for part in text[end..].split_word_bounds() {
        end += part.len();
        if end <= at {
            continue;
        }
        let last = part.chars().next_back();
        let next = text[end..].chars().next();
        if last.is_some_and(in_word) {
            return end;
        }
        // The end of a line is one of a word, and so is that of several marks.
        if last.is_some_and(|c| !c.is_whitespace()) && next.is_none_or(breaks_line) {
            return end;
        }
        if last.is_some_and(is_mark) && !next.is_some_and(is_mark) {
            let marks = text[at..end].trim_start().chars().count();
            if marks > 1 {
                return end;
            }
        }
    }
    text.len()
}

/// The next place before `at` a word starts.
pub fn previous_word(text: &str, at: usize) -> usize {
    let mut start = at;
    for part in text[..at].split_word_bounds().rev() {
        start -= part.len();
        if part.chars().next().is_some_and(in_word) {
            return start;
        }
        if part.chars().next().is_some_and(is_mark) && !text[..start].chars().next_back().is_some_and(is_mark) {
            let marks = text[start..at].trim_end().chars().count();
            if marks > 1 {
                return start;
            }
        }
    }
    0
}

/// Somewhere before `at` where a segment starts for sure.
fn segment_start(text: &str, at: usize) -> usize {
    let mut from = at;
    for (i, c) in text[..at].char_indices().rev() {
        if c == '\n' || at - i > 200 && c == ' ' {
            break;
        }
        from = i;
    }
    from
}

/// The segment a double click at `at` selects: that after it, or that before when
/// `before` or at the end of a line.
pub fn segment(text: &str, at: usize, before: bool) -> (usize, usize) {
    let mut from = segment_start(text, at);
    let mut last = (at, at);
    for part in text[from..].split_word_bounds() {
        let to = from + part.len();
        if part.chars().all(breaks_line) {
            if to > at {
                return last;
            }
        } else if to > at || (before && to == at) {
            return (from, to);
        }
        last = (from, to);
        from = to;
    }
    last
}

/// The end of the sentence after `at`, and the start of the one before.
pub fn next_sentence(text: &str, at: usize) -> usize {
    let ends = text.split_sentence_bound_indices().map(|(i, s)| i + s.len());
    ends.into_iter().find(|end| *end > at).unwrap_or(text.len())
}

pub fn previous_sentence(text: &str, at: usize) -> usize {
    let starts = text.split_sentence_bound_indices().map(|(i, _)| i);
    starts.take_while(|start| *start < at).last().unwrap_or(0)
}

/// UTF-16 units before a byte, and back. A place in the middle of a character is the
/// one before it.
pub fn units(text: &str, byte: usize) -> usize {
    text[..floor(text, byte)].encode_utf16().count()
}

pub fn byte_of(text: &str, units: usize) -> usize {
    let mut left = units;
    for (at, c) in text.char_indices() {
        if left < c.len_utf16() {
            return at;
        }
        left -= c.len_utf16();
    }
    text.len()
}

pub fn floor(text: &str, mut byte: usize) -> usize {
    byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}
