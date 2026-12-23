//! Programs of macOS.
//!
//! `codesign` refuses a program with data behind its image. The last part of an
//! image is the table of the names of its symbols, so the archive becomes the
//! end of that table, and the segment that holds it grows. The table is read by
//! offsets, so more bytes in it change nothing.
//!
//! An Apple Silicon Mac starts nothing without a signature. The linker made one
//! for the shell; here it is made again over the whole file, without a
//! certificate, as the linkers do it. Signing for people replaces it.

use ring::digest::{SHA256, digest};

use crate::bytes::{damaged, get16, get32, get64, pad, put32, put64, small};

pub const X86_64: u32 = 0x0100_0007;
pub const ARM64: u32 = 0x0100_000c;
pub const MAGIC: u32 = 0xfeed_facf;

const HEADER: usize = 32;
const SEGMENT: u32 = 0x19;
const SYMBOLS: u32 = 0x2;
const SIGNATURE: u32 = 0x1d;
/// The memory pages of Apple Silicon; those of Intel fit in them.
const PAGE: usize = 1 << 14;

/// Where the commands are that change.
struct Image {
    cpu: u32,
    symbols: usize,
    signature: Option<usize>,
    /// The segment with the tables of the linker.
    link: usize,
    text: usize,
}

impl Image {
    fn read(data: &[u8]) -> Result<Self, String> {
        if get32(data, 0)? != MAGIC {
            return Err(damaged("no 64-bit Mach-O"));
        }
        let (mut symbols, mut signature, mut link, mut text) = (None, None, None, None);
        let mut at = HEADER;
        for _ in 0..get32(data, 16)? {
            match get32(data, at)? {
                SYMBOLS => symbols = Some(at),
                SIGNATURE => signature = Some(at),
                SEGMENT => match data.get(at + 8..at + 24) {
                    Some(b"__LINKEDIT\0\0\0\0\0\0") => link = Some(at),
                    Some(b"__TEXT\0\0\0\0\0\0\0\0\0\0") => text = Some(at),
                    _ => {}
                },
                _ => {}
            }
            let size = get32(data, at + 4)? as usize;
            if size < 8 {
                return Err(damaged("an empty load command"));
            }
            at += size;
        }
        let missing = || damaged("a load command is missing");
        Ok(Self {
            cpu: get32(data, 4)?,
            symbols: symbols.ok_or_else(missing)?,
            signature,
            link: link.ok_or_else(missing)?,
            text: text.ok_or_else(missing)?,
        })
    }

    /// Cuts the signature off.
    fn unsign(&self, data: &mut Vec<u8>) -> Result<(), String> {
        let Some(at) = self.signature else {
            return Ok(());
        };
        let start = get32(data, at + 8)? as usize;
        if start > 0 {
            let end = start + get32(data, at + 12)? as usize;
            if end != data.len() {
                return Err(damaged("its signature is not at the end"));
            }
            data.truncate(start);
        }
        Ok(())
    }

    /// Makes the segment of the linker reach to `end`.
    fn stretch(&self, data: &mut [u8], end: usize) -> Result<(), String> {
        let start = usize::try_from(get64(data, self.link + 40)?).unwrap_or(usize::MAX);
        let size = end
            .checked_sub(start)
            .ok_or_else(|| damaged("its link data"))?;
        put64(data, self.link + 48, size as u64)?;
        put64(data, self.link + 32, size.next_multiple_of(PAGE) as u64)
    }

    /// Makes the table of names reach to the end of the file.
    fn stretch_names(&self, data: &mut [u8]) -> Result<(), String> {
        let end = data.len();
        let start = get32(data, self.symbols + 16)? as usize;
        let size = end
            .checked_sub(start)
            .ok_or_else(|| damaged("its symbols"))?;
        put32(data, self.symbols + 20, small(size)?)
    }

    /// Signs without a certificate. `name` is the identifier of the program.
    fn sign(&self, data: &mut Vec<u8>, name: &str) -> Result<(), String> {
        let Some(command) = self.signature else {
            if self.cpu == ARM64 {
                return Err(damaged("no place for a signature"));
            }
            let end = data.len();
            return self.stretch(data, end);
        };
        pad(data, 16);
        self.stretch_names(data)?;
        let start = data.len();
        let size = Signature::size(name, start);
        put32(data, command + 8, small(start)?)?;
        put32(data, command + 12, small(size)?)?;
        self.stretch(data, start + size)?;
        let text = (get64(data, self.text + 40)?, get64(data, self.text + 48)?);
        let signature = Signature { name, text }.make(data)?;
        data.extend(signature);
        data.resize(start + size, 0);
        Ok(())
    }
}

/// Puts the archive in. Gives its offset; the caller writes the slot in
/// `finish`, before the signature covers it.
pub fn attach(
    data: &mut Vec<u8>,
    archive: &[u8],
    name: &str,
    finish: impl FnOnce(&mut [u8], usize) -> Result<(), String>,
) -> Result<(), String> {
    let image = Image::read(data)?;
    image.unsign(data)?;
    let names = get32(data, image.symbols + 16)? as usize;
    let end = names + get32(data, image.symbols + 20)? as usize;
    // Behind the names there is nothing but what fills a page or a word.
    if data
        .get(end..)
        .is_none_or(|rest| rest.iter().any(|b| *b != 0))
    {
        return Err(damaged("the names of its symbols are not at the end"));
    }
    pad(data, 16);
    let start = data.len();
    data.extend_from_slice(archive);
    image.stretch_names(data)?;
    finish(data, start)?;
    image.sign(data, name)
}

/// Takes everything from `start` out again. The result has no signature.
pub fn detach(data: &mut Vec<u8>, start: usize) -> Result<(), String> {
    let image = Image::read(data)?;
    image.unsign(data)?;
    data.truncate(start);
    image.stretch_names(data)?;
    if let Some(command) = image.signature {
        put32(data, command + 8, 0)?;
        put32(data, command + 12, 0)?;
    }
    image.stretch(data, start)
}

/// A signature of one code directory: the hashes of the pages of the file.
struct Signature<'s> {
    name: &'s str,
    /// The offset and the size of the segment with the code.
    text: (u64, u64),
}

const HASHED: usize = 1 << 12;
const HASH: usize = 32;
/// The outer blob with one entry.
const OUTER: usize = 20;
const DIRECTORY: usize = 88;

impl Signature<'_> {
    fn size(name: &str, code: usize) -> usize {
        let hashes = OUTER + DIRECTORY + name.len() + 1 + code.div_ceil(HASHED) * HASH;
        hashes.next_multiple_of(16)
    }

    fn make(&self, code: &[u8]) -> Result<Vec<u8>, String> {
        let pages = code.len().div_ceil(HASHED);
        let hashes = DIRECTORY + self.name.len() + 1;
        let size = hashes + pages * HASH;
        let mut out = Vec::with_capacity(OUTER + size);
        // All numbers of a signature are big-endian.
        let mut words = |list: &[u32]| {
            for w in list {
                out.extend(w.to_be_bytes());
            }
        };
        words(&[0xfade_0cc0, small(OUTER + size)?, 1, 0, small(OUTER)?]);
        words(&[
            0xfade_0c02,
            small(size)?,
            0x2_0400,
            // Without a certificate, and by a linker: codesign may replace it.
            0x2_0002,
            small(hashes)?,
            small(DIRECTORY)?,
            0,
            small(pages)?,
            small(code.len())?,
        ]);
        // 32 bytes of SHA-256 for each page of 2^12.
        words(&[u32::from_be_bytes([32, 2, 0, 12]), 0, 0, 0, 0]);
        let main_program = 1_u64;
        for n in [0, self.text.0, self.text.1, main_program] {
            out.extend(n.to_be_bytes());
        }
        out.extend(self.name.as_bytes());
        out.push(0);
        for page in code.chunks(HASHED) {
            out.extend(digest(&SHA256, page).as_ref());
        }
        Ok(out)
    }
}

/// Whether the image has a signature.
pub fn is_signed(data: &[u8]) -> Result<bool, String> {
    let image = Image::read(data)?;
    image
        .signature
        .map_or(Ok(false), |at| Ok(get32(data, at + 8)? > 0))
}

/// A universal program: a big-endian list of the images, then these, each at a
/// multiple of a memory page. Intel comes first, as `lipo` has it.
pub fn join(mut images: Vec<(u32, &[u8])>) -> Result<Vec<u8>, String> {
    images.sort_by_key(|(cpu, _)| *cpu);
    if images.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err("the two builds are for the same processor".into());
    }
    let mut out = Vec::new();
    for n in [0xcafe_babe, small(images.len())?] {
        out.extend(n.to_be_bytes());
    }
    let mut at = PAGE;
    for (cpu, image) in &images {
        let kind = get32(image, 8)?;
        for n in [*cpu, kind, small(at)?, small(image.len())?, PAGE.ilog2()] {
            out.extend(n.to_be_bytes());
        }
        at = (at + image.len()).next_multiple_of(PAGE);
    }
    for (_, image) in &images {
        pad(&mut out, PAGE);
        out.extend_from_slice(image);
    }
    Ok(out)
}

/// Whether an image is a program for one of the two processors.
pub fn cpu(data: &[u8]) -> Result<u32, String> {
    if get16(data, 0)? == 0 {
        return Err(damaged("no Mach-O"));
    }
    get32(data, 4)
}
