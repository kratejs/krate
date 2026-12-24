//! Krate patch: the characters and clusters of a text, which take 24 bytes a
//! character, or 2 and a table while nobody reads them.

use alloc::boxed::Box;
use alloc::vec::Vec;
use std::sync::OnceLock;

use super::{Character, CharacterFlags, ShapedCluster, ShapedClusterFlags, Whitespace};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Text {
    pub characters: Vec<Character>,
    pub shaped_clusters: Vec<ShapedCluster>,
}

/// For texts in which each cluster is one character, in order.
#[derive(Clone, Debug)]
struct Packed {
    /// Glyphs and their advances, as bits: the advance depends on what comes next.
    glyphs: Box<[(u32, u32)]>,
    /// Flags, white space and style.
    kinds: Box<[u64]>,
    /// For each character its glyph and its kind.
    text: Box<[[u8; 2]]>,
}

/// A [`Text`] that is unpacked by the first who reads it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Packable {
    open: OnceLock<Text>,
    /// As in `open`, when both are there.
    packed: Option<Packed>,
}

impl PartialEq for Packable {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl Packable {
    #[inline]
    pub(super) fn get(&self) -> &Text {
        self.open.get_or_init(|| {
            let packed = self.packed.as_ref();
            packed.map_or_else(Text::default, Packed::unpack)
        })
    }

    pub(super) fn get_mut(&mut self) -> &mut Text {
        self.get();
        self.packed = None;
        self.open.get_mut().expect("it was opened above")
    }

    pub(super) fn pack(&mut self) {
        let Some(text) = self.open.get() else {
            return;
        };
        if self.packed.is_none() {
            self.packed = Packed::new(text);
        }
        if self.packed.is_some() {
            self.open.take();
        }
    }

    pub(super) fn is_packed(&self) -> bool {
        self.open.get().is_none() && self.packed.is_some()
    }
}

/// The place of `value` in a table of at most 256.
fn place<T: PartialEq>(table: &mut Vec<T>, value: T) -> Option<u8> {
    let at = table.iter().position(|known| *known == value);
    let at = at.unwrap_or_else(|| {
        table.push(value);
        table.len() - 1
    });
    u8::try_from(at).ok()
}

impl Packed {
    fn new(text: &Text) -> Option<Self> {
        let count = text.characters.len();
        if count != text.shaped_clusters.len() {
            return None;
        }
        let (mut glyphs, mut kinds) = (Vec::new(), Vec::new());
        let mut out = Vec::with_capacity(count);
        let mut byte = 0;
        for (n, (character, cluster)) in text.characters.iter().zip(&text.shaped_clusters).enumerate() {
            if character.text_byte_start != byte || cluster.chars_range() != (n as u32..n as u32 + 1) {
                return None;
            }
            byte += character.flags.len_utf8() as u32;
            let kind = u64::from(cluster.flags.bits())
                | u64::from(character.flags.bits()) << 32
                | (character.whitespace as u64) << 40
                | u64::from(character.style_index) << 48;
            let glyph = (cluster.glyph_offset, cluster.advance.to_bits());
            out.push([place(&mut glyphs, glyph)?, place(&mut kinds, kind)?]);
        }
        let bytes = size_of::<Self>() + 8 * (glyphs.len() + kinds.len()) + 2 * count;
        (bytes < 24 * count).then(|| Self {
            glyphs: glyphs.into(),
            kinds: kinds.into(),
            text: out.into(),
        })
    }

    fn unpack(&self) -> Text {
        let mut byte = 0;
        let characters = self.text.iter().map(|[_, kind]| {
            let kind = self.kinds[usize::from(*kind)];
            let flags = CharacterFlags::from_bits((kind >> 32) as u8);
            let text_byte_start = byte;
            byte += flags.len_utf8() as u32;
            Character {
                text_byte_start,
                style_index: (kind >> 48) as u16,
                whitespace: Whitespace::from_u8((kind >> 40) as u8),
                flags,
            }
        });
        let clusters = (0u32..).zip(&self.text).map(|(n, [glyph, kind])| {
            let (glyph, advance) = self.glyphs[usize::from(*glyph)];
            let flags = ShapedClusterFlags::from_bits(self.kinds[usize::from(*kind)] as u32);
            ShapedCluster::new(n..n + 1, glyph, flags, f32::from_bits(advance))
        });
        Text {
            characters: characters.collect(),
            shaped_clusters: clusters.collect(),
        }
    }
}
