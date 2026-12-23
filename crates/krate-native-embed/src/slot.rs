//! The place in the shell that tells where the archive is: a mark of 16 bytes,
//! then the offset and the length as 64-bit numbers. Zeros: there is none.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

pub(crate) const MARK: usize = 16;
pub(crate) const SIZE: usize = MARK + 16;

/// Written by [`crate::exe`]. A shell must hold these bytes once, so nothing
/// else in this crate has them as they are.
#[used]
static SLOT: [u8; SIZE] = *b"\xf7KRATE-APP-SLOT\xf7\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// The mark, put together at run time.
pub(crate) fn mark() -> [u8; MARK] {
    let mut mark = *b"\xd6js`ud\x0c`qq\x0crmnu\xd6";
    for b in &mut mark {
        *b ^= 0x21;
    }
    mark
}

fn parse(slot: &[u8]) -> Option<(u64, u64)> {
    let number = |at: usize| {
        let bytes = slot.get(at..at + 8)?.try_into().ok()?;
        Some(u64::from_le_bytes(bytes))
    };
    let (offset, len) = (number(MARK)?, number(MARK + 8)?);
    (offset > 0).then_some((offset, len))
}

/// Where the archive of the running program is, from the start of its image.
pub(crate) fn own() -> Option<(u64, u64)> {
    // The compiler must not take the zeros of the source for the content.
    // SAFETY: a valid, aligned static.
    #[allow(unsafe_code)]
    let slot = unsafe { std::ptr::read_volatile(&raw const SLOT) };
    parse(&slot)
}

/// Where the slot of an image is, and what it says.
pub(crate) fn find(image: &[u8]) -> Result<(usize, Option<(u64, u64)>), String> {
    let mark = mark();
    let mut places = image
        .windows(MARK)
        .enumerate()
        .filter(|(_, w)| w[0] == mark[0] && *w == mark)
        .map(|(i, _)| i);
    let (Some(at), None) = (places.next(), places.next()) else {
        return Err("this shell cannot carry an app: it is no krate-shell of this version".into());
    };
    let slot = image.get(at..at + SIZE);
    let slot = slot.ok_or("this shell is cut off")?;
    Ok((at, parse(slot)))
}

const FAT: u32 = 0xcafe_babe;

/// The start of the image for `cpu` in a universal macOS program; 0 in a plain
/// one. `None` takes the first.
pub(crate) fn image_start(file: &mut File, cpu: Option<u32>) -> io::Result<u64> {
    let mut head = [0; 8];
    file.seek(SeekFrom::Start(0))?;
    if file.read_exact(&mut head).is_err() {
        return Ok(0);
    }
    let number = |b: &[u8], at: usize| -> u32 {
        let bytes = b.get(at..at + 4).and_then(|b| b.try_into().ok());
        u32::from_be_bytes(bytes.unwrap_or_default())
    };
    if number(&head, 0) != FAT {
        return Ok(0);
    }
    for _ in 0..number(&head, 4).min(16) {
        let mut arch = [0; 20];
        file.read_exact(&mut arch)?;
        if cpu.is_none_or(|c| c == number(&arch, 0)) {
            return Ok(number(&arch, 8).into());
        }
    }
    Err(io::Error::other("no image for this processor"))
}

/// The processor of this program, as macOS names it.
pub(crate) fn own_cpu() -> Option<u32> {
    Some(if cfg!(target_arch = "aarch64") {
        crate::macho::ARM64
    } else {
        crate::macho::X86_64
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_is_the_one_in_the_slot() {
        assert_eq!(mark(), SLOT[..MARK]);
        assert_eq!(own(), None);
    }

    #[test]
    fn a_shell_has_one_slot() {
        let mut image = vec![1; 40];
        assert!(find(&image).is_err());
        image.extend(SLOT);
        assert_eq!(find(&image), Ok((40, None)));
        image[40 + MARK] = 9;
        image[40 + MARK + 8] = 7;
        assert_eq!(find(&image), Ok((40, Some((9, 7)))));
        image.extend(SLOT);
        assert!(find(&image).is_err());
    }
}
