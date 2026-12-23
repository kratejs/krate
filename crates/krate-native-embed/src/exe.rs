//! Puts an app into a shell, and takes it out again.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::bytes::{damaged, get16, get32, pad, put64};
use crate::resources::Resources;
use crate::{macho, pe, slot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Elf,
    Pe,
    MachO,
}

/// What a program is made for, by the names of Go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Machine {
    pub os: &'static str,
    pub arch: &'static str,
}

fn kind(data: &[u8]) -> Result<Kind, String> {
    match data.get(..4) {
        Some(b"\x7fELF") => Ok(Kind::Elf),
        Some([b'M', b'Z', ..]) => Ok(Kind::Pe),
        Some(_) if get32(data, 0)? == macho::MAGIC => Ok(Kind::MachO),
        _ => Err(damaged("neither ELF, PE nor Mach-O")),
    }
}

/// Reads for which system and processor a program is.
pub fn machine(path: &Path) -> Result<Machine, String> {
    let read = || -> io::Result<Vec<u8>> {
        let mut head = Vec::new();
        File::open(path)?.take(4096).read_to_end(&mut head)?;
        Ok(head)
    };
    let head = read().map_err(|e| format!("{}: {e}", path.display()))?;
    if head.starts_with(&[0xca, 0xfe, 0xba, 0xbe]) {
        return Ok(Machine {
            os: "darwin",
            arch: "universal",
        });
    }
    let arch = |arm: bool, intel: bool| match (arm, intel) {
        (true, _) => Ok("arm64"),
        (_, true) => Ok("amd64"),
        _ => Err(damaged("its processor is not supported")),
    };
    Ok(match kind(&head)? {
        Kind::Elf => {
            let cpu = get16(&head, 18)?;
            Machine {
                os: "linux",
                arch: arch(cpu == 183, cpu == 62)?,
            }
        }
        Kind::Pe => {
            let cpu = pe::cpu(&head)?;
            Machine {
                os: "windows",
                arch: arch(cpu == pe::ARM64, cpu == pe::X64)?,
            }
        }
        Kind::MachO => {
            let cpu = macho::cpu(&head)?;
            Machine {
                os: "darwin",
                arch: arch(cpu == macho::ARM64, cpu == macho::X86_64)?,
            }
        }
    })
}

/// Gives a Windows program its icon and its version. Other programs have no
/// such things.
pub fn dress(program: &mut Vec<u8>, resources: &Resources) -> Result<(), String> {
    match kind(program)? {
        Kind::Pe => pe::dress(program, resources),
        Kind::Elf | Kind::MachO => Ok(()),
    }
}

/// Puts an archive into a copy of the shell. `name` is the id of the app, for
/// the signature that a Mac needs.
pub fn attach(shell: &mut Vec<u8>, archive: &[u8], name: &str) -> Result<(), String> {
    let kind = kind(shell)?;
    let (place, there) = slot::find(shell)?;
    if there.is_some() {
        return Err("the shell has an app already".into());
    }
    let mark = |data: &mut [u8], start: usize| {
        put64(data, place + slot::MARK, start as u64)?;
        put64(data, place + slot::MARK + 8, archive.len() as u64)
    };
    match kind {
        Kind::Elf => {
            pad(shell, 16);
            let start = shell.len();
            shell.extend_from_slice(archive);
            mark(shell, start)
        }
        Kind::Pe => {
            let start = pe::attach(shell, archive)?;
            mark(shell, start)
        }
        Kind::MachO => macho::attach(shell, archive, name, mark),
    }
}

/// The shell of a program without its app, and unsigned.
pub fn detach(program: &mut Vec<u8>) -> Result<(), String> {
    let kind = kind(program)?;
    let (place, Some((start, _))) = slot::find(program)? else {
        return Ok(());
    };
    let start = usize::try_from(start).map_err(|_| damaged("the place of its app"))?;
    if start > program.len() || start < place {
        return Err(damaged("the place of its app"));
    }
    put64(program, place + slot::MARK, 0)?;
    put64(program, place + slot::MARK + 8, 0)?;
    match kind {
        Kind::Elf => {
            program.truncate(start);
            Ok(())
        }
        Kind::Pe => pe::detach(program, start),
        Kind::MachO => macho::detach(program, start),
    }
}

/// Puts the images for several processors into one program of macOS.
pub fn join(images: &[&[u8]]) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    for image in images {
        if kind(image)? != Kind::MachO {
            return Err("the two builds differ in a file that is no program of macOS".into());
        }
        all.push((macho::cpu(image)?, *image));
    }
    macho::join(all)
}

/// Whether a macOS image has a signature, be it one without a certificate.
pub fn is_signed(program: &[u8]) -> Result<bool, String> {
    macho::is_signed(program)
}
