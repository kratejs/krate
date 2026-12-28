//! The resources of a Windows program: its icon, the version that the Explorer
//! shows, and the manifest that asks for sharp text on every screen.

use std::fmt::Write as _;

const ICON: u32 = 3;
const ICONS: u32 = 14;
const VERSION: u32 = 16;
const MANIFEST: u32 = 24;
const ENGLISH: u32 = 0x0409;

/// What the resources say of the app.
#[derive(Debug, Clone, Default)]
pub struct Resources {
    pub app_id: String,
    pub product: String,
    /// The name of the file.
    pub program: String,
    /// As the app writes it.
    pub version: String,
    /// Four numbers, for the system.
    pub numbers: [u16; 4],
    pub publisher: String,
    /// Square PNG or DIB images with their width.
    pub icons: Vec<(u32, Vec<u8>)>,
}

/// A text for XML.
pub fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c < ' ' && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn wide(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

fn words(data: &mut Vec<u8>) {
    data.resize(data.len().next_multiple_of(4), 0);
}

/// One block of a version: its length, that of the value, its kind and name.
fn block(name: &str, text: bool, count: usize, value: &[u8], inner: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 2];
    out.extend(u16::try_from(count).unwrap_or(u16::MAX).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(wide(name));
    words(&mut out);
    out.extend(value);
    for block in inner {
        words(&mut out);
        out.extend(block);
    }
    let len = u16::try_from(out.len()).unwrap_or(u16::MAX);
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

impl Resources {
    fn version(&self) -> Vec<u8> {
        let n = self.numbers.map(u32::from);
        let (high, low) = (n[0] << 16 | n[1], n[2] << 16 | n[3]);
        let fixed: Vec<u8> = [
            0xfeef_04bd,
            0x1_0000,
            high,
            low,
            high,
            low,
            0x3f,
            0,
            0x4_0004,
            1,
            0,
            0,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        let numbers = self.numbers.map(|n| n.to_string()).join(".");
        let name = self.program.trim_end_matches(".exe");
        let texts = [
            ("CompanyName", &*self.publisher),
            ("FileDescription", &self.product),
            ("FileVersion", &numbers),
            ("InternalName", name),
            ("OriginalFilename", &self.program),
            ("ProductName", &self.product),
            ("ProductVersion", &self.version),
        ];
        let texts = texts.map(|(name, text)| {
            let value = wide(text);
            block(name, true, value.len() / 2, &value, &[])
        });
        // English in Unicode.
        let table = block("040904B0", true, 0, &[], &texts);
        let texts = block("StringFileInfo", true, 0, &[], &[table]);
        let language = block("Translation", false, 4, &[0x09, 0x04, 0xb0, 0x04], &[]);
        let languages = block("VarFileInfo", true, 0, &[], &[language]);
        block(
            "VS_VERSION_INFO",
            false,
            fixed.len(),
            &fixed,
            &[texts, languages],
        )
    }

    fn manifest(&self) -> Vec<u8> {
        let mut out = String::new();
        let numbers = self.numbers.map(|n| n.to_string()).join(".");
        let _ = write!(
            out,
            include_str!("manifest.xml"),
            id = xml(&self.app_id),
            version = numbers,
            product = xml(&self.product)
        );
        out.into_bytes()
    }

    /// The list of the images of the icon. The images are resources of their own.
    fn icon_list(&self) -> Vec<u8> {
        let count = u16::try_from(self.icons.len()).unwrap_or(0);
        let mut out: Vec<u8> = [0, 1, count]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        for (id, (width, image)) in (1_u16..).zip(&self.icons) {
            // 0 stands for 256.
            let width = u8::try_from(*width).unwrap_or(0);
            out.extend([width, width, 0, 0, 1, 0, 32, 0]);
            out.extend(u32::try_from(image.len()).unwrap_or(0).to_le_bytes());
            out.extend(id.to_le_bytes());
        }
        out
    }

    /// The section with all of them, for a place in memory: a directory of kinds,
    /// one of names for each kind, one of languages for each name.
    pub(crate) fn section(&self, address: u32) -> Vec<u8> {
        let icons = (1..).zip(self.icons.iter().map(|(_, image)| image.clone()));
        let mut kinds: Vec<(u32, Vec<(u32, Vec<u8>)>)> = Vec::new();
        if !self.icons.is_empty() {
            kinds.push((ICON, icons.collect()));
            kinds.push((ICONS, vec![(1, self.icon_list())]));
        }
        kinds.push((VERSION, vec![(1, self.version())]));
        kinds.push((MANIFEST, vec![(1, self.manifest())]));
        lay_out(&kinds, address)
    }
}

const DIRECTORY: usize = 16;
const ENTRY: usize = 8;
const LEAF: usize = 16;
const DEEPER: u32 = 1 << 31;

fn lay_out(kinds: &[(u32, Vec<(u32, Vec<u8>)>)], address: u32) -> Vec<u8> {
    let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let table = |entries: usize| DIRECTORY + ENTRY * entries;
    let resources: usize = kinds.iter().map(|(_, r)| r.len()).sum();
    let names = table(kinds.len());
    let languages = names + kinds.iter().map(|(_, r)| table(r.len())).sum::<usize>();
    let leaves = languages + resources * table(1);
    let data = leaves + resources * LEAF;

    let head = |out: &mut Vec<u8>, entries: usize| {
        out.extend([0; 14]);
        out.extend(u16::try_from(entries).unwrap_or(0).to_le_bytes());
    };
    let entry = |out: &mut Vec<u8>, id: u32, to: u32| {
        out.extend(id.to_le_bytes());
        out.extend(to.to_le_bytes());
    };
    let mut out = Vec::new();
    head(&mut out, kinds.len());
    let mut at = names;
    for (kind, all) in kinds {
        entry(&mut out, *kind, DEEPER | number(at));
        at += table(all.len());
    }
    let mut at = languages;
    for (_, all) in kinds {
        head(&mut out, all.len());
        for (id, _) in all {
            entry(&mut out, *id, DEEPER | number(at));
            at += table(1);
        }
    }
    for i in 0..resources {
        head(&mut out, 1);
        entry(&mut out, ENGLISH, number(leaves + i * LEAF));
    }
    let mut at = data;
    let all = || kinds.iter().flat_map(|(_, r)| r).map(|(_, data)| data);
    for data in all() {
        for n in [address.saturating_add(number(at)), number(data.len()), 0, 0] {
            out.extend(n.to_le_bytes());
        }
        at = (at + data.len()).next_multiple_of(4);
    }
    for data in all() {
        out.extend(data);
        words(&mut out);
    }
    out
}
