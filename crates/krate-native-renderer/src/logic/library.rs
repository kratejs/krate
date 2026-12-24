//! The library of compiled pages as a file, checked before it is loaded.
#![allow(unsafe_code)]

use std::io::Read;
use std::path::Path;

use krate_logic_abi::{AHEAD, Ahead, ENTRY, Entry, VERSION};
use krate_native_embed::sha256;

/// The tables at the start of a library are within this.
const HEADERS: u64 = 64 * 1024;

/// Loads the library and gives its function. `hash` is what the program has of
/// the library it unpacked; a file beside the program has none, and is checked
/// for being whole only: signing changes its bytes after the build.
///
/// A library that was cut off is not for the loader of the system: it maps what
/// the headers name and ends the program when that is not there.
pub fn load(path: &Path, hash: Option<&str>) -> Result<Library, String> {
    // The headers say how long the file has to be; only a hash needs the rest.
    let failed = |e: std::io::Error| e.to_string();
    let mut file = std::fs::File::open(path).map_err(failed)?;
    let length = file.metadata().map_err(failed)?.len();
    let mut data = Vec::new();
    let most = if hash.is_some() { length } else { HEADERS };
    Read::by_ref(&mut file)
        .take(most)
        .read_to_end(&mut data)
        .map_err(failed)?;
    if hash.is_some_and(|h| sha256(&data) != h) {
        return Err("the file is not the one in the program".into());
    }
    match needed(&data) {
        Some(n) if n <= length => {}
        Some(n) => return Err(format!("the file is cut off: {length} of {n} bytes")),
        None => return Err("the file is no library of this system".into()),
    }
    drop(data);
    // SAFETY: the library of this app, which the build put there; it only
    // defines functions.
    let library = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
    // SAFETY: the name is that of a function of this type.
    let entry = *unsafe { library.get::<Entry>(ENTRY.as_bytes()) }.map_err(|e| e.to_string())?;
    // SAFETY: as above. Older libraries have none.
    let ahead = unsafe { library.get::<Ahead>(AHEAD.as_bytes()) };
    let ahead = ahead.ok().map(|f| *f);
    // Its code and its values live as long as the program.
    std::mem::forget(library);
    Ok(Library { entry, ahead })
}

/// What a library exports.
#[derive(Clone, Copy, Debug)]
pub struct Library {
    pub entry: Entry,
    ahead: Option<Ahead>,
}

impl Library {
    /// Of a program that has the logic in it.
    pub fn linked(entry: Entry) -> Self {
        Library { entry, ahead: None }
    }

    /// Makes what the next document needs that does not depend on it, on the
    /// calling thread, which need not be that of the documents.
    pub fn prepare(&self) {
        if let Some(ahead) = self.ahead {
            // SAFETY: a function of a library that stays loaded; it takes no
            // arguments and may run on any thread.
            unsafe { ahead(VERSION) };
        }
    }
}

/// The bytes at `at` as a number.
fn number(data: &[u8], at: u64, bytes: usize, big: bool) -> Option<u64> {
    let at = usize::try_from(at).ok()?;
    let part = data.get(at..at.checked_add(bytes)?)?;
    let add = |n: u64, b: &u8| n << 8 | u64::from(*b);
    Some(if big {
        part.iter().fold(0, add)
    } else {
        part.iter().rev().fold(0, add)
    })
}

/// How long a file with these headers is at least. `None` when it is no ELF,
/// Mach-O or PE file, or its headers are not all there.
pub fn needed(data: &[u8]) -> Option<u64> {
    let le = |at, bytes| number(data, at, bytes, false);
    let magic = data.get(..4)?;
    if magic == b"\x7fELF" {
        // 64 bits, little endian.
        if data.get(4..6)? != [2, 1] {
            return None;
        }
        let (programs, size, count) = (le(0x20, 8)?, le(0x36, 2)?, le(0x38, 2)?);
        let sections = le(0x28, 8)?.checked_add(le(0x3a, 2)? * le(0x3c, 2)?)?;
        let mut end = sections.max(programs.checked_add(size * count)?);
        for i in 0..count {
            let at = programs.checked_add(i * size)?;
            end = end.max(le(at + 8, 8)?.checked_add(le(at + 32, 8)?)?);
        }
        Some(end)
    } else if magic == [0xcf, 0xfa, 0xed, 0xfe] {
        let mut at = 32u64;
        let mut end = at;
        for _ in 0..le(16, 4)? {
            let (command, size) = (le(at, 4)?, le(at + 4, 4)?);
            // LC_SEGMENT_64: where it is in the file and how long.
            if command == 0x19 {
                end = end.max(le(at + 40, 8)?.checked_add(le(at + 48, 8)?)?);
            }
            at = at.checked_add(size.max(8))?;
        }
        Some(end.max(at))
    } else if magic == [0xca, 0xfe, 0xba, 0xbe] {
        // One file for several processors.
        let be = |at| number(data, at, 4, true);
        let mut end = 8;
        for i in 0..be(4)? {
            end = end.max(be(16 + i * 20)?.checked_add(be(20 + i * 20)?)?);
        }
        Some(end)
    } else if magic.starts_with(b"MZ") {
        let pe = le(0x3c, 4)?;
        let at = usize::try_from(pe).ok()?;
        if data.get(at..at.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let (count, optional) = (le(pe + 6, 2)?, le(pe + 20, 2)?);
        let first = pe + 24 + optional;
        let mut end = first + count * 40;
        for i in 0..count {
            let section = first + i * 40;
            end = end.max(le(section + 20, 4)? + le(section + 16, 4)?);
        }
        Some(end)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(data: &mut [u8], at: usize, value: u64, bytes: usize) {
        data[at..at + bytes].copy_from_slice(&value.to_le_bytes()[..bytes]);
    }

    #[test]
    fn each_system_says_how_long_its_libraries_are() {
        let mut elf = vec![0; 200];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        put(&mut elf, 0x20, 64, 8);
        put(&mut elf, 0x36, 56, 2);
        put(&mut elf, 0x38, 1, 2);
        put(&mut elf, 64 + 8, 1000, 8);
        put(&mut elf, 64 + 32, 500, 8);
        assert_eq!(needed(&elf), Some(1500));
        put(&mut elf, 0x28, 2000, 8);
        put(&mut elf, 0x3a, 64, 2);
        put(&mut elf, 0x3c, 2, 2);
        assert_eq!(needed(&elf), Some(2128));

        let mut mac = vec![0; 200];
        mac[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        put(&mut mac, 16, 1, 4);
        put(&mut mac, 32, 0x19, 4);
        put(&mut mac, 36, 72, 4);
        put(&mut mac, 32 + 40, 4096, 8);
        put(&mut mac, 32 + 48, 100, 8);
        assert_eq!(needed(&mac), Some(4196));
        let mut fat = vec![0; 48];
        fat[..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
        fat[7] = 1;
        fat[16..20].copy_from_slice(&4096u32.to_be_bytes());
        fat[20..24].copy_from_slice(&50u32.to_be_bytes());
        assert_eq!(needed(&fat), Some(4146));

        let mut pe = vec![0; 200];
        pe[..2].copy_from_slice(b"MZ");
        put(&mut pe, 0x3c, 64, 4);
        pe[64..68].copy_from_slice(b"PE\0\0");
        put(&mut pe, 64 + 6, 1, 2);
        put(&mut pe, 64 + 24 + 16, 512, 4);
        put(&mut pe, 64 + 24 + 20, 1024, 4);
        assert_eq!(needed(&pe), Some(1536));

        assert_eq!(needed(b"MZ"), None);
        assert_eq!(needed(&elf[..40]), None);
        assert_eq!(needed(b"not a library"), None);
    }
}
