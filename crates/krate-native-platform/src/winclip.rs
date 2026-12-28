//! The byte formats of the Windows clipboard.

use std::path::PathBuf;

use crate::clipboard::{HTML, PNG, RTF};

const START: &str = "<!--StartFragment-->";
const END: &str = "<!--EndFragment-->";

/// The names under which formats are registered. Any other keeps its own.
const NAMES: [(&str, &str); 3] = [
    (HTML, "HTML Format"),
    (RTF, "Rich Text Format"),
    (PNG, "PNG"),
];

pub(crate) fn registered_name(mime: &str) -> &str {
    NAMES
        .iter()
        .find(|(m, _)| *m == mime)
        .map_or(mime, |(_, name)| name)
}

pub(crate) fn mime_name(registered: &str) -> &str {
    NAMES
        .iter()
        .find(|(_, name)| name.eq_ignore_ascii_case(registered))
        .map_or(registered, |(mime, _)| mime)
}

/// Wraps a fragment, or a whole document, in the "HTML Format" envelope: a
/// header of byte offsets, then the document with marks around the fragment.
pub(crate) fn encode_html(html: &str) -> Vec<u8> {
    let lower = html.to_ascii_lowercase();
    let body = lower.find("<body").and_then(|at| {
        let start = at + lower[at..].find('>')? + 1;
        let end = lower.rfind("</body")?;
        (start <= end).then_some((start, end))
    });
    let doc = match body {
        _ if html.contains(START) => html.to_owned(),
        Some((start, end)) => {
            let (head, rest) = html.split_at(start);
            let (inner, tail) = rest.split_at(end - start);
            format!("{head}{START}{inner}{END}{tail}")
        }
        None => format!("<html><body>\r\n{START}{html}{END}\r\n</body></html>"),
    };
    let header = |start: usize, end: usize, first: usize, last: usize| {
        format!(
            "Version:0.9\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{first:010}\r\nEndFragment:{last:010}\r\n"
        )
    };
    // The numbers have a fixed width, so the length does not depend on them.
    let n = header(0, 0, 0, 0).len();
    let first = doc.find(START).map_or(0, |i| i + START.len());
    let last = doc.find(END).unwrap_or(doc.len()).max(first);
    let mut out = header(n, n + doc.len(), n + first, n + last).into_bytes();
    out.extend_from_slice(doc.as_bytes());
    out
}

/// The fragment. Some programs write wrong offsets, so the marks and then the
/// whole document are the second and third choice.
pub(crate) fn decode_html(data: &[u8]) -> String {
    let data = trim_nul(data);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let mut offsets = [None; 4];
    for line in data.split(|b| *b == b'\n') {
        let line = String::from_utf8_lossy(line);
        let Some((key, value)) = line.split_once(':').filter(|(k, _)| !k.contains('<')) else {
            break;
        };
        let slot = ["StartFragment", "EndFragment", "StartHTML", "EndHTML"]
            .iter()
            .position(|k| *k == key);
        if let Some(slot) = slot {
            offsets[slot] = value.trim().parse::<usize>().ok();
        }
    }
    let part = |a: Option<usize>, b: Option<usize>| data.get(a?..b?).filter(|p| !p.is_empty());
    if let Some(p) = part(offsets[0], offsets[1]) {
        return text(p);
    }
    let all = text(data);
    if let Some((_, rest)) = all.split_once(START) {
        return rest.split_once(END).map_or(rest, |(f, _)| f).to_owned();
    }
    if let Some(p) = part(offsets[2], offsets[3]) {
        return text(p);
    }
    all.find('<').map_or(String::new(), |i| all[i..].to_owned())
}

pub(crate) fn trim_nul(mut data: &[u8]) -> &[u8] {
    while let [rest @ .., 0] = data {
        data = rest;
    }
    data
}

/// `CF_HDROP`: a `DROPFILES` header and the paths in UTF-16.
pub(crate) fn encode_files(paths: &[PathBuf]) -> Vec<u8> {
    const HEADER: u32 = 20;
    let mut out = Vec::new();
    // The offset of the paths, a point, no client coordinates, UTF-16.
    for n in [HEADER, 0, 0, 0, 1] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    let mut put = |unit: u16| out.extend_from_slice(&unit.to_le_bytes());
    for path in paths {
        path.to_string_lossy().encode_utf16().for_each(&mut put);
        put(0);
    }
    put(0);
    out
}

/// UTF-16 text with its end, as `CF_UNICODETEXT` has it.
pub(crate) fn encode_text(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

/// Always UTF-16, however short: `decode_text` would have to guess.
pub(crate) fn decode_utf16(data: &[u8]) -> String {
    let units = data
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    let units: Vec<u16> = units.take_while(|u| *u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// The pixels of a device independent bitmap of 24 or 32 bits, as rows of RGBA
/// from the top. `None` for one of another kind or one that is cut off.
pub(crate) fn decode_bitmap(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let word = |at: usize| -> Option<u32> {
        let bytes = data.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let (header, width) = (word(0)?, word(4)?);
    let height = word(8)?.cast_signed();
    let (bits, compression) = (word(12)? >> 16, word(16)?);
    let tall = height.unsigned_abs();
    if header < 40 || width == 0 || tall == 0 || width > 1 << 15 || tall > 1 << 15 {
        return None;
    }
    let mut start = header as usize;
    let mut masks = [0x00ff_0000, 0xff00, 0xff, 0xff00_0000];
    match (bits, compression) {
        (24 | 32, 0) => {}
        // BI_BITFIELDS and BI_ALPHABITFIELDS: the masks are behind the old header
        // and inside a newer one.
        (32, 3 | 6) => {
            for (n, mask) in masks.iter_mut().take(3).enumerate() {
                *mask = word(40 + 4 * n)?;
            }
            masks[3] = if header >= 56 || compression == 6 {
                word(52)?
            } else {
                0
            };
            if header == 40 {
                start += if compression == 6 { 16 } else { 12 };
            }
        }
        _ => return None,
    }
    // Colors the system may use on a small palette.
    start += word(32)? as usize * 4;
    let step = bits as usize / 8;
    let (width, tall) = (width as usize, tall as usize);
    let stride = (width * step).next_multiple_of(4);
    let rows = data.get(start..start.checked_add(stride * tall)?)?;
    let part = |pixel: u32, mask: u32| {
        let most = mask.checked_shr(mask.trailing_zeros()).unwrap_or(0);
        let value = (pixel & mask).checked_shr(mask.trailing_zeros());
        let value = u64::from(value.unwrap_or(0)) * 255;
        value.checked_div(most.into()).unwrap_or(0) as u8
    };
    let mut out = Vec::with_capacity(width * tall * 4);
    for y in 0..tall {
        let row = if height > 0 { tall - 1 - y } else { y };
        for pixel in rows[row * stride..][..width * step].chunks_exact(step) {
            let last = pixel.get(3).copied().unwrap_or(0);
            let pixel = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], last]);
            out.extend(masks.map(|mask| part(pixel, mask)));
        }
    }
    // Most programs leave the fourth byte at 0 and mean an opaque image.
    if out.iter().skip(3).step_by(4).all(|a| *a == 0) {
        out.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    }
    Some((width as u32, tall as u32, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_survives_its_envelope() {
        for (html, fragment) in [
            ("<b>caf\u{e9}</b>", "<b>caf\u{e9}</b>"),
            ("<html><BODY class=x>hi</BODY></html>", "hi"),
            ("", ""),
        ] {
            let mut data = encode_html(html);
            data.push(0);
            assert_eq!(decode_html(&data), fragment, "{html}");
        }
    }

    #[test]
    fn html_with_wrong_offsets_is_read() {
        let marks = b"Version:0.9\r\nStartFragment:9999999\r\nEndFragment:-1\r\n<p><!--StartFragment-->x<!--EndFragment--></p>";
        assert_eq!(decode_html(marks), "x");
        assert_eq!(decode_html(b"<i>bare</i>\0\0"), "<i>bare</i>");
        assert_eq!(decode_html(b""), "");
    }

    #[test]
    fn files_and_text_are_utf16() {
        let data = encode_files(&["C:\\a".into(), "D:\\\u{e9}".into()]);
        assert_eq!(data[0], 20);
        assert_eq!(data.len(), 20 + 2 * (5 + 5 + 1));
        assert_eq!(decode_utf16(&data[20..]), "C:\\a");
        assert_eq!(decode_utf16(&encode_text("a\u{1f600}")), "a\u{1f600}");
        assert_eq!(decode_utf16(&encode_text("a")), "a");
    }

    #[test]
    fn formats_have_two_names() {
        assert_eq!(registered_name("text/html"), "HTML Format");
        assert_eq!(mime_name("html format"), "text/html");
        assert_eq!(registered_name("application/x-own"), "application/x-own");
        assert_eq!(mime_name("application/x-own"), "application/x-own");
    }

    #[test]
    fn bitmaps_of_other_programs() {
        let header = |size: u32, height: i32, bits: u32, compression: u32| {
            let mut out = Vec::new();
            for n in [size, 2, height.cast_unsigned(), 1 | bits << 16, compression] {
                out.extend_from_slice(&n.to_le_bytes());
            }
            out.resize(size as usize, 0);
            out
        };
        // 24 bits from the bottom, with rows that end at 4 bytes.
        let mut plain = header(40, 2, 24, 0);
        plain.extend([1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0]);
        let want = vec![9, 8, 7, 255, 12, 11, 10, 255, 3, 2, 1, 255, 6, 5, 4, 255];
        assert_eq!(decode_bitmap(&plain), Some((2, 2, want)));
        assert_eq!(decode_bitmap(&plain[..plain.len() - 1]), None);
        // 32 bits from the top without alpha, masks behind the header.
        let mut masked = header(40, -1, 32, 3);
        for mask in [0xffu32, 0xff00, 0x00ff_0000] {
            masked.extend_from_slice(&mask.to_le_bytes());
        }
        masked.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        let want = vec![1, 2, 3, 255, 4, 5, 6, 255];
        assert_eq!(decode_bitmap(&masked), Some((2, 1, want)));
        // What this program writes comes back.
        let pixels = [3, 2, 1, 128, 6, 5, 4, 255];
        let own = crate::wv2::bitmap(2, 1, &pixels).expect("a bitmap");
        let want = vec![1, 2, 3, 128, 4, 5, 6, 255];
        assert_eq!(decode_bitmap(&own), Some((2, 1, want)));
        assert_eq!(decode_bitmap(&header(40, 1, 8, 0)), None);
        assert_eq!(decode_bitmap(b"BM"), None);
    }
}
