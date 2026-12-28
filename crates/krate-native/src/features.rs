//! What a UI wants of the webview: the features that a memory profile may
//! switch off, and the devices a page asks for.
//!
//! This reads text and is generous. A feature that is missed breaks the app, and
//! one too many only costs memory.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use krate_config::native::NativeFeatures;
use krate_native_proto::manifest::Features;
use rayon::prelude::*;
use regex::Regex;

/// Larger files are data and not looked at.
const MAX_SIZE: u64 = 8 << 20;

/// What one text or a whole UI uses.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Uses {
    pub features: Features,
    pub camera: bool,
    pub microphone: bool,
    pub screen: bool,
    pub location: bool,
    /// The file and the line that ask for a device first.
    pub at: Option<(String, usize)>,
}

struct Patterns {
    media: Regex,
    audio: Regex,
    gl: Regex,
    rtc: Regex,
    editable: Regex,
    spell: Regex,
    devices: Regex,
    capture: Regex,
    screen: Regex,
    location: Regex,
    video: Regex,
    no_video: Regex,
    sound: Regex,
    no_sound: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    let new = |p: &str| Regex::new(p).expect("a valid pattern");
    Patterns {
        media: new(
            r#"(?i)<(?:video|audio)[\s>/]|\bnew\s+Audio\s*\(|\bMediaSource\b|\bHTML(?:Media|Video|Audio)Element\b|createElement(?:NS)?\(\s*(?:[^,)]*,\s*)?["'`](?:video|audio)["'`]"#,
        ),
        audio: new(r"\b(?:Offline|webkit)?AudioContext\b"),
        gl: new(r#"getContext\(\s*["'`](?:webgl2?|experimental-webgl)["'`]"#),
        rtc: new(r"\b(?:webkit)?RTCPeerConnection\b|\bget(?:User|Display)Media\b"),
        editable: new(r"(?i)\bcontent-?editable\b"),
        spell: new(r"(?i)\bspell-?check\b"),
        devices: new(r"\bget(?:User|Display)Media\b|\bgeolocation\b"),
        capture: new(r"\bgetUserMedia\b"),
        screen: new(r"\bgetDisplayMedia\b"),
        location: new(r"\bgeolocation\b"),
        video: new(r"\bvideo\s*:"),
        no_video: new(r"\bvideo\s*:\s*(?:false|!1|0)\b"),
        sound: new(r"\baudio\s*:"),
        no_sound: new(r"\baudio\s*:\s*(?:false|!1|0)\b"),
    }
});

/// The start of a text, which ends between two characters.
fn start_of(text: &str, len: usize) -> &str {
    &text[..text.floor_char_boundary(len)]
}

/// `spellcheck="false"` asks for none.
fn checks_spelling(p: &Patterns, text: &str) -> bool {
    p.spell.find_iter(text).any(|m| {
        let value =
            start_of(&text[m.end()..], 24).trim_start_matches([' ', ':', '=', '"', '\'', '{']);
        !["false", "!1", "0"].iter().any(|no| value.starts_with(no))
    })
}

/// What one text uses, in the file with this name.
pub fn scan(file: &str, text: &str) -> Uses {
    let p = &*PATTERNS;
    let webrtc = p.rtc.is_match(text);
    let mut uses = Uses {
        features: Features {
            // A page that captures or streams shows what it gets.
            media: webrtc || p.media.is_match(text),
            webaudio: p.audio.is_match(text),
            webgl: p.gl.is_match(text),
            webrtc,
            spellcheck: p.editable.is_match(text) || checks_spelling(p, text),
        },
        screen: p.screen.is_match(text),
        location: p.location.is_match(text) && text.contains("navigator"),
        ..Uses::default()
    };
    for m in p.capture.find_iter(text) {
        // The constraints of a call, when they stand there.
        let near = start_of(&text[m.end()..], 160);
        let (video, sound) = (p.video.is_match(near), p.sound.is_match(near));
        let unknown = !video && !sound;
        uses.camera |= unknown || (video && !p.no_video.is_match(near));
        uses.microphone |= unknown || (sound && !p.no_sound.is_match(near));
    }
    if uses.asks() {
        let first = p.devices.find(text).map_or(0, |m| m.start());
        uses.at = Some((file.to_owned(), 1 + text[..first].matches('\n').count()));
    }
    uses
}

impl Uses {
    fn asks(&self) -> bool {
        self.captures() || self.location
    }

    /// Whether a page wants the camera, the microphone or the screen.
    pub fn captures(&self) -> bool {
        self.camera || self.microphone || self.screen
    }

    pub(crate) fn and(self, o: Self) -> Self {
        let (a, b) = (self.features, o.features);
        Self {
            features: Features {
                media: a.media || b.media,
                webaudio: a.webaudio || b.webaudio,
                webgl: a.webgl || b.webgl,
                webrtc: a.webrtc || b.webrtc,
                spellcheck: a.spellcheck || b.spellcheck,
            },
            camera: self.camera || o.camera,
            microphone: self.microphone || o.microphone,
            screen: self.screen || o.screen,
            location: self.location || o.location,
            at: self.at.or(o.at),
        }
    }

    /// What the pages and scripts below a directory use, which is a built UI.
    pub fn of_directory(dir: &Path) -> Self {
        let mut files = Vec::new();
        list(dir, &mut files);
        files.sort_unstable();
        let read = |path: &PathBuf| {
            let small = path.metadata().is_ok_and(|m| m.len() <= MAX_SIZE);
            let bytes = small.then(|| std::fs::read(path).ok()).flatten()?;
            let file = crate::project::relative(dir, path);
            Some(scan(&file, &String::from_utf8_lossy(&bytes)))
        };
        // In the order of the files, so that the first use stays the first.
        let found: Vec<Self> = files.par_iter().filter_map(read).collect();
        found.into_iter().fold(Self::default(), Self::and)
    }

    /// The devices in the words of the config.
    pub fn devices(&self) -> Vec<String> {
        let all = [
            (self.camera, "camera"),
            (self.microphone, "microphone"),
            (self.screen, "screen"),
            (self.location, "location"),
        ];
        let used = all.iter().filter(|(used, _)| *used);
        used.map(|(_, name)| (*name).to_owned()).collect()
    }

    /// The features, where the config does not say otherwise.
    pub fn features_with(&self, config: &NativeFeatures) -> Features {
        let found = &self.features;
        Features {
            media: config.media.unwrap_or(found.media),
            webaudio: config.web_audio.unwrap_or(found.webaudio),
            webgl: config.web_gl.unwrap_or(found.webgl),
            webrtc: config.web_rtc.unwrap_or(found.webrtc),
            spellcheck: config.spell_check.unwrap_or(found.spellcheck),
        }
    }
}

fn list(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !entry.file_name().to_string_lossy().starts_with('.') {
                list(&path, out);
            }
        } else if let Some(ending) = path.extension() {
            let ending = ending.to_string_lossy().to_ascii_lowercase();
            if ["html", "htm", "js", "mjs", "cjs"].contains(&&*ending) {
                out.push(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_a_page_asks_for() {
        let cases: [(&str, &[&str]); 8] = [
            ("fetch('/x')", &[]),
            (
                "navigator.mediaDevices.getUserMedia({ video: true })",
                &["camera"],
            ),
            (
                "getUserMedia({ audio: true, video: false })",
                &["microphone"],
            ),
            (
                "getUserMedia({audio:true,video:{width:640}})",
                &["camera", "microphone"],
            ),
            ("getUserMedia(constraints)", &["camera", "microphone"]),
            (
                "navigator.mediaDevices.getDisplayMedia({video:true})",
                &["screen"],
            ),
            ("navigator.geolocation.getCurrentPosition(f)", &["location"]),
            ("const geolocation = 1", &[]),
        ];
        for (text, want) in cases {
            assert_eq!(scan("a.js", text).devices(), want, "{text}");
        }
        let uses = scan("a.js", "\n\nnavigator.geolocation");
        assert_eq!(uses.at, Some(("a.js".into(), 3)));
    }

    #[test]
    fn features_of_the_webview() {
        let on = |text: &str| {
            let f = scan("", text).features;
            let all = [
                (f.media, "media"),
                (f.webaudio, "webaudio"),
                (f.webgl, "webgl"),
                (f.webrtc, "webrtc"),
                (f.spellcheck, "spellcheck"),
            ];
            let on = all.iter().filter(|(on, _)| *on).map(|(_, name)| *name);
            on.collect::<Vec<_>>().join(" ")
        };
        let cases = [
            ("<p>video</p>", ""),
            ("<video src=x>", "media"),
            ("document.createElement('audio')", "media"),
            ("new AudioContext()", "webaudio"),
            ("c.getContext(\"webgl2\")", "webgl"),
            ("c.getContext('2d')", ""),
            ("new RTCPeerConnection()", "media webrtc"),
            ("<div contenteditable>", "spellcheck"),
            ("<input spellcheck=\"false\">", ""),
            ("{spellCheck:!1}", ""),
            (
                "<textarea spellcheck>\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
                "spellcheck",
            ),
        ];
        for (text, want) in cases {
            assert_eq!(on(text), want, "{text}");
        }
        let config = NativeFeatures {
            media: Some(false),
            web_gl: Some(true),
            ..NativeFeatures::default()
        };
        let f = scan("", "<video>").features_with(&config);
        assert!(!f.media && f.webgl);
    }

    #[test]
    fn a_built_ui() {
        let dir = tempfile::tempdir().expect("a directory");
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("below")).expect("created");
            std::fs::write(path, text).expect("written");
        };
        write("index.html", "<video src=a>");
        write("b/x.js", "\nnavigator.geolocation");
        write("a/y.mjs", "getUserMedia({video:true})");
        write(".krate/z.js", "new AudioContext()");
        write("a/y.js.map", "RTCPeerConnection");
        let uses = Uses::of_directory(dir.path());
        assert_eq!(uses.devices(), ["camera", "location"]);
        assert!(uses.features.media && !uses.features.webaudio);
        assert_eq!(uses.at, Some(("a/y.mjs".into(), 1)));
    }
}
