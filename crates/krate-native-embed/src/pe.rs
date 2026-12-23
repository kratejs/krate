//! Programs of Windows. The archive is data after the image, which the loader
//! ignores and a signature covers.

use crate::bytes::{damaged, get16, get32, pad, put16, put32, small};
use crate::resources::Resources;

pub const X64: u16 = 0x8664;
pub const ARM64: u16 = 0xaa64;

const SECTION: usize = 40;
/// Of the data directories.
const RESOURCES: usize = 2;
const CERTIFICATES: usize = 4;

struct Image {
    /// The header for the loader.
    optional: usize,
    sections: usize,
    count: usize,
}

impl Image {
    fn read(data: &[u8]) -> Result<Self, String> {
        let at = get32(data, 0x3c)? as usize;
        if data.get(..2) != Some(b"MZ") || data.get(at..at + 4) != Some(b"PE\0\0") {
            return Err(damaged("no PE"));
        }
        let optional = at + 24;
        if get16(data, optional)? != 0x20b {
            return Err(damaged("no 64-bit PE"));
        }
        Ok(Self {
            optional,
            sections: optional + get16(data, at + 20)? as usize,
            count: get16(data, at + 6)? as usize,
        })
    }

    fn directory(&self, n: usize) -> usize {
        self.optional + 112 + 8 * n
    }

    /// Where the content of the image ends, without what is behind it.
    fn end(&self, data: &[u8]) -> Result<usize, String> {
        let mut end = 0;
        for i in 0..self.count {
            let s = self.sections + SECTION * i;
            end = end.max(get32(data, s + 20)? as usize + get32(data, s + 16)? as usize);
        }
        Ok(end)
    }
}

pub fn cpu(data: &[u8]) -> Result<u16, String> {
    let image = Image::read(data)?;
    get16(data, image.optional - 20)
}

/// Cuts the certificates off, which are always the last.
fn unsign(image: &Image, data: &mut Vec<u8>) -> Result<(), String> {
    let at = image.directory(CERTIFICATES);
    let start = get32(data, at)? as usize;
    if start > 0 {
        data.truncate(start);
        put32(data, at, 0)?;
        put32(data, at + 4, 0)?;
    }
    Ok(())
}

/// Gives the program its icon, version and manifest, and makes it one that
/// opens no console.
pub fn dress(data: &mut Vec<u8>, resources: &Resources) -> Result<(), String> {
    let image = Image::read(data)?;
    unsign(&image, data)?;
    if image.end(data)? < data.len() {
        return Err("the program has data behind its image already".into());
    }
    let o = image.optional;
    let (memory, disk) = (get32(data, o + 32)?, get32(data, o + 36)?);
    let header = image.sections + SECTION * image.count;
    let room = get32(data, o + 60)? as usize;
    let free = data.get(header..header + SECTION);
    if header + SECTION > room || free.is_none_or(|f| f.iter().any(|b| *b != 0)) {
        return Err(damaged("no room for one more section"));
    }
    if ![memory, disk].iter().all(|n| n.is_power_of_two()) {
        return Err(damaged("its alignment"));
    }
    let mut address = 0;
    for i in 0..image.count {
        let s = image.sections + SECTION * i;
        let size = get32(data, s + 8)?.max(get32(data, s + 16)?);
        address = address.max(get32(data, s + 12)?.saturating_add(size));
    }
    let address = address
        .checked_next_multiple_of(memory)
        .ok_or_else(|| damaged("its size"))?;
    let content = resources.section(address);
    let size = small(content.len())?;
    pad(data, disk as usize);
    let start = small(data.len())?;
    data.extend(&content);
    pad(data, disk as usize);
    let on_disk = small(data.len())? - start;

    // The old resources stay where they are, and nothing names them.
    data[header..header + 8].copy_from_slice(b".krate\0\0");
    for (at, n) in [(8, size), (12, address), (16, on_disk), (20, start)] {
        put32(data, header + at, n)?;
    }
    // Initialized data that can be read.
    put32(data, header + 36, 0x4000_0040)?;
    put16(
        data,
        o - 18,
        u16::try_from(image.count + 1).unwrap_or(u16::MAX),
    )?;
    let initialized = get32(data, o + 8)?;
    put32(data, o + 8, initialized.saturating_add(on_disk))?;
    put32(data, o + 56, (address + size).next_multiple_of(memory))?;
    // The checksum, which only drivers need.
    put32(data, o + 64, 0)?;
    // For windows, without a console.
    put16(data, o + 68, 2)?;
    let at = image.directory(RESOURCES);
    put32(data, at, address)?;
    put32(data, at + 4, size)
}

/// Appends the archive and gives its offset.
pub fn attach(data: &mut Vec<u8>, archive: &[u8]) -> Result<usize, String> {
    let image = Image::read(data)?;
    unsign(&image, data)?;
    pad(data, 16);
    let start = data.len();
    data.extend_from_slice(archive);
    // Certificates begin at a multiple of eight.
    pad(data, 16);
    Ok(start)
}

pub fn detach(data: &mut Vec<u8>, start: usize) -> Result<(), String> {
    let image = Image::read(data)?;
    unsign(&image, data)?;
    data.truncate(start);
    Ok(())
}
