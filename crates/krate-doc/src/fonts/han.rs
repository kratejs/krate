//! Core Text can paint the installed PingFang faces whose outlines
//! are unavailable to cross-platform outline readers.
#![allow(unsafe_code)]

use objc2_core_foundation::{CFRange, CFRetained, CFString, CFURL, CFURLPathStyle};
use objc2_core_text::{CTFont, CTFontDescriptor, CTFontUIFontType, kCTFontURLAttribute};
use parley::fontique::{
    Attributes, Blob, Collection, FamilyId, FontInfo, GenericFamily, QueryFont, Script,
    SourceCache, SourceId, SourceInfo, SourceKind,
};
use skrifa::{MetadataProvider, Tag, raw::FileRef, string::StringId};
use std::sync::OnceLock;

struct NativeFace {
    info: FontInfo,
    data: Blob<u8>,
    face: Face,
}

struct Installed {
    sc: Option<FamilyId>,
    tc: Option<FamilyId>,
    ui: Vec<FamilyId>,
}

static INSTALLED: OnceLock<Installed> = OnceLock::new();

pub(super) fn install(c: &mut Collection) {
    INSTALLED.get_or_init(|| Installed {
        sc: c.family_id("Heiti SC"),
        tc: c.family_id("Heiti TC"),
        ui: c.generic_families(GenericFamily::SystemUi).collect(),
    });
    if let Some(id) = c.family_id("Hiragino Kaku Gothic ProN") {
        for script in [b"Hira", b"Kana"] {
            let key = Script::from_bytes(*script);
            let old = c.fallback_families(key).collect::<Vec<_>>();
            c.set_fallbacks(key, std::iter::once(id).chain(old));
        }
        let key = (Script::from_bytes(*b"Hani"), "ja");
        let old = c.fallback_families(key).collect::<Vec<_>>();
        c.set_fallbacks(key, std::iter::once(id).chain(old));
    }
}

#[derive(Clone, Copy)]
enum Face {
    Simplified,
    Traditional,
    UiText,
    UiDisplay,
}

impl Face {
    fn font(self) -> Option<CFRetained<CTFont>> {
        let name = match self {
            Self::Simplified => "PingFangSC-Regular",
            Self::Traditional => "PingFangTC-Regular",
            Self::UiText | Self::UiDisplay => {
                let size = if matches!(self, Self::UiText) {
                    16.
                } else {
                    24.
                };
                // SAFETY: obtain the UI cascade through Core Text. The sample
                // consists of exactly one UTF-16 unit in the supplied range.
                return Some(unsafe {
                    CTFont::new_ui_font_for_language(CTFontUIFontType::System, size, None)?
                        .for_string(&CFString::from_str("東"), CFRange::new(0, 1))
                });
            }
        };
        // SAFETY: the string lives across the call and a null matrix means identity.
        let font = unsafe { CTFont::with_name(&CFString::from_str(name), 16., std::ptr::null()) };
        (unsafe { font.post_script_name() }.to_string() == name).then_some(font)
    }
}

fn load(which: Face) -> Option<NativeFace> {
    let font = which.font()?;
    // SAFETY: the font is retained and these are copies of its names.
    let (family, postscript) = unsafe {
        (
            font.family_name().to_string(),
            font.post_script_name().to_string(),
        )
    };
    let (prefix, _) = postscript.rsplit_once('-')?;
    // SAFETY: the attribute has Core Foundation ownership, and the
    // dynamic downcast verifies the type before accessing the URL.
    let url = unsafe { font.attribute(kCTFontURLAttribute)? }
        .downcast::<CFURL>()
        .ok()?;
    let path = url.file_system_path(CFURLPathStyle::CFURLPOSIXPathStyle)?;
    let source = SourceInfo::new(
        SourceId::new(),
        SourceKind::Path(std::path::Path::new(&path.to_string()).into()),
    );
    let data = SourceCache::default().get(&source)?;
    for (index, face) in FileRef::new(data.as_ref()).ok()?.fonts().enumerate() {
        let Ok(face) = face else { continue };
        let index = u32::try_from(index).ok()?;
        if !face
            .localized_strings(StringId::FAMILY_NAME)
            .any(|n| n.to_string() == family)
            || !face
                .localized_strings(StringId::POSTSCRIPT_NAME)
                .any(|n| n.to_string().split('-').next() == Some(prefix))
            || face.table_data(Tag::new(b"hvgl")).is_none()
        {
            continue;
        }
        let info = FontInfo::from_source(
            SourceInfo::new(SourceId::new(), SourceKind::Memory(data.clone())),
            index,
        )?;
        return Some(NativeFace {
            info,
            data: data.clone(),
            face: which,
        });
    }
    None
}

static SC: OnceLock<Option<NativeFace>> = OnceLock::new();
static UI_TEXT: OnceLock<Option<NativeFace>> = OnceLock::new();
static UI_DISPLAY: OnceLock<Option<NativeFace>> = OnceLock::new();
static TC: OnceLock<Option<NativeFace>> = OnceLock::new();

pub(crate) fn is_native(data: &peniko::FontData) -> bool {
    native_face(data).is_some()
}

fn native_face(data: &peniko::FontData) -> Option<&'static NativeFace> {
    [&SC, &TC, &UI_TEXT, &UI_DISPLAY]
        .into_iter()
        .filter_map(|v| v.get()?.as_ref())
        .find(|f| f.data.id() == data.data.id() && f.info.index() == data.index)
}

pub(crate) fn descriptor(data: &peniko::FontData) -> Option<CFRetained<CTFontDescriptor>> {
    let face = native_face(data)?;
    // SAFETY: a descriptor copied from a live Core Text font.
    Some(unsafe { face.face.font()?.font_descriptor() })
}

pub(super) fn fallback(
    old: &QueryFont,
    attrs: Attributes,
    language: Option<&str>,
    first: Option<FamilyId>,
    size: f32,
) -> Option<QueryFont> {
    let lang = language.unwrap_or("").split(['-', '_']).next()?;
    if matches!(lang, "ko" | "ja") {
        return None;
    }
    let ids = INSTALLED.get()?;
    let family = Some(old.family.0);
    if family != ids.sc && family != ids.tc {
        return None;
    }
    let traditional = language.is_some_and(|s| {
        s.split(['-', '_']).any(|part| {
            ["tw", "hk", "mo", "hant"]
                .iter()
                .any(|t| part.eq_ignore_ascii_case(t))
        })
    });
    let selected = if traditional || family == ids.tc {
        TC.get_or_init(|| load(Face::Traditional))
    } else if lang.is_empty() && first.is_some_and(|id| ids.ui.contains(&id)) {
        if size < 20. {
            UI_TEXT.get_or_init(|| load(Face::UiText))
        } else {
            UI_DISPLAY.get_or_init(|| load(Face::UiDisplay))
        }
    } else {
        SC.get_or_init(|| load(Face::Simplified))
    }
    .as_ref()?;
    let info = &selected.info;
    Some(QueryFont {
        family: old.family,
        blob: selected.data.clone(),
        index: info.index(),
        synthesis: info.synthesis(attrs.width, attrs.style, attrs.weight),
        charmap_index: info.charmap_index(),
    })
}
