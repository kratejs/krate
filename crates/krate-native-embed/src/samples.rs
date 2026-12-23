//! The smallest programs of each kind that can carry an app, for tests on other
//! systems. They have the headers of real ones and no code.

use crate::macho::{ARM64, MAGIC, X86_64};
use crate::pe;
use crate::slot;

fn words<const N: usize>(list: [u32; N]) -> impl Iterator<Item = u8> {
    list.into_iter().flat_map(u32::to_le_bytes)
}

fn shell_data() -> Vec<u8> {
    let mut data = slot::mark().to_vec();
    data.resize(slot::SIZE, 0);
    data
}

/// A program for `linux`, `windows` or `darwin` on `amd64` or `arm64`.
pub fn program(os: &str, arch: &str) -> Vec<u8> {
    let arm = arch == "arm64";
    match os {
        "windows" => windows(arm),
        "darwin" => mac(arm),
        _ => {
            let mut out = b"\x7fELF\x02\x01\x01".to_vec();
            out.resize(18, 0);
            out.push(if arm { 183 } else { 62 });
            out.resize(64, 0);
            out.extend(shell_data());
            out
        }
    }
}

fn windows(arm: bool) -> Vec<u8> {
    let mut out = vec![0; 0x400];
    out[..2].copy_from_slice(b"MZ");
    out[0x3c] = 0x80;
    let mut put = |at: usize, data: &[u8]| out[at..at + data.len()].copy_from_slice(data);
    put(0x80, b"PE\0\0");
    put(0x84, &(if arm { pe::ARM64 } else { pe::X64 }).to_le_bytes());
    // One section, and 240 bytes of header for the loader.
    put(0x86, &[1, 0]);
    put(0x94, &[240, 0]);
    let header = 0x98;
    put(header, &[0x0b, 2]);
    for (at, n) in [
        (32, 0x1000_u32),
        (36, 0x200),
        (56, 0x2000),
        (60, 0x400),
        (108, 16),
    ] {
        put(header + at, &n.to_le_bytes());
    }
    put(header + 68, &[3, 0]);
    let section = header + 240;
    put(section, b".data");
    for (at, n) in [(8, 0x200_u32), (12, 0x1000), (16, 0x200), (20, 0x400)] {
        put(section + at, &n.to_le_bytes());
    }
    out.extend(shell_data());
    out.resize(0x600, 0);
    out
}

fn mac(arm: bool) -> Vec<u8> {
    const DATA: u32 = 0x400;
    const LINK: u32 = 0x800;
    const NAMES: u32 = 16;
    let segment = |name: &[u8], start: u32, size: u32| {
        let mut out: Vec<u8> = words([0x19, 72]).collect();
        out.extend(name);
        out.resize(24, 0);
        for n in [start, size, start, size] {
            out.extend(u64::from(n).to_le_bytes());
        }
        out.extend(words([1, 1, 0, 0]));
        out
    };
    let commands = [
        segment(b"__TEXT", 0, LINK),
        segment(b"__LINKEDIT", LINK, NAMES + 32),
        words([0x2, 24, LINK, 0, LINK, NAMES]).collect(),
        words([0x1d, 16, LINK + NAMES, 32]).collect(),
    ];
    let size: usize = commands.iter().map(Vec::len).sum();
    let cpu = if arm { ARM64 } else { X86_64 };
    let size = u32::try_from(size).unwrap_or(0);
    let mut out: Vec<u8> = words([MAGIC, cpu, 0, 2, 4, size, 0, 0]).collect();
    out.extend(commands.concat());
    out.resize(DATA as usize, 0);
    out.extend(shell_data());
    out.resize((LINK + NAMES + 32) as usize, 0);
    out
}
