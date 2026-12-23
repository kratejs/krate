//! Input methods: what a page hears while text is composed, and what it shows.

use krate_doc::Button;
use krate_native_platform::{ViewRef, WindowRef};
use krate_native_renderer::window::{Ime, WindowEvent};

use crate::paper::{Stage, play};

const PAGE: &str = r#"<input id=i value=ab><textarea id=t></textarea><input id=p type=password><button id=b>b</button>
<script>
globalThis.heard = [];
for (const type of ['keydown', 'compositionstart', 'beforeinput', 'compositionupdate', 'input', 'compositionend', 'keyup', 'change'])
  addEventListener(type, (e) => heard.push([type, e.data ?? e.key ?? '', e.inputType ?? '', e.isComposing ?? '', e.keyCode ?? '', e.target.value].join(' ')));
globalThis.take = () => heard.splice(0).join('|');
</script>"#;

fn ime(s: &Stage, w: WindowRef, event: Ime) {
    s.app.window(w, WindowEvent::Ime(event));
}

fn preedit(s: &Stage, w: WindowRef, text: &str) {
    ime(
        s,
        w,
        Ime::Preedit(text.into(), Some((text.len(), text.len()))),
    );
}

fn take(s: &Stage, v: ViewRef) -> Vec<String> {
    let all = s.query(v, "take()").expect("the events");
    let all: String = serde_json::from_str(&all).expect("a text");
    all.split('|').map(|l| l.trim_end().to_owned()).collect()
}

#[test]
fn a_composition_is_told_as_in_a_browser() {
    play(&[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        assert_eq!(s.windows()[0].caret.get(), None);
        s.query(v, "(el('i').focus(), 1)").expect("a focus");
        s.until("a caret", || s.windows()[0].caret.get().is_some());
        s.key(w, "End", 0);
        take(s, v);

        s.app.window(
            w,
            WindowEvent::KeyDown {
                key: "Process".into(),
                mods: 0,
                repeat: false,
            },
        );
        preedit(s, w, "に");
        preedit(s, w, "にほ");
        assert_eq!(
            take(s, v),
            [
                "keydown Process  false 229 ab",
                "compositionstart     ab",
                "compositionupdate に    ab",
                "beforeinput に insertCompositionText true  ab",
                "input に insertCompositionText true  abに",
                "compositionupdate にほ    abに",
                "beforeinput にほ insertCompositionText true  abに",
                "input にほ insertCompositionText true  abにほ",
            ]
        );
        // The candidates belong at the caret, which moved.
        ime(s, w, Ime::Commit("日本".into()));
        assert_eq!(
            take(s, v),
            [
                "compositionupdate 日本    abにほ",
                "beforeinput 日本 insertCompositionText true  abにほ",
                "input 日本 insertCompositionText true  ab日本",
                "compositionend 日本    ab日本",
            ]
        );

        // One that is given up leaves nothing.
        preedit(s, w, "x");
        take(s, v);
        ime(s, w, Ime::Preedit(String::new(), None));
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"ab日本\""));
        assert_eq!(
            take(s, v).last().map(String::as_str),
            Some("compositionend     ab日本")
        );

        // Text without a composition can be kept out.
        take(s, v);
        ime(s, w, Ime::Commit("é".into()));
        let told = [
            "beforeinput é insertText false  ab日本",
            "input é insertText false  ab日本é",
        ];
        assert_eq!(take(s, v), told);
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"ab日本é\""));
        let no = "(el('i').addEventListener('beforeinput', (e) => e.preventDefault(), { once: true }), 1)";
        s.query(v, no).expect("a listener");
        ime(s, w, Ime::Commit("no".into()));
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"ab日本é\""));

        // A click elsewhere keeps what is there and ends it.
        preedit(s, w, "y");
        take(s, v);
        s.click(w, s.middle(v, "#t"), Button::Main);
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"ab日本éy\""));
        assert_eq!(take(s, v)[0], "compositionend y    ab日本éy");
        s.until("the caret", || s.windows()[0].caret.get().is_some());
        ime(s, w, Ime::Commit("t".into()));
        assert_eq!(s.query(v, "el('t').value").as_deref(), Ok("\"t\""));

        // No input method may read a password.
        s.click(w, s.middle(v, "#p"), Button::Main);
        s.until("no caret", || s.windows()[0].caret.get().is_none());
    });
}

#[test]
fn what_is_composed_is_underlined_and_the_caret_is_told() {
    play(&[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        s.click(w, s.middle(v, "#i"), Button::Main);
        s.until("a caret", || s.windows()[0].caret.get().is_some());
        let [_, y, width, height] = s.windows()[0].caret.get().expect("a caret");
        let window = s.windows()[0].clone();
        preedit(s, w, "mmm");
        s.until("a wider caret", || {
            window.caret.get().is_some_and(|c| c[2] > width + 10.0)
        });
        // A dark line under the three letters, no longer than what is composed. The
        // border of the field is longer.
        let bottom = (y + height) as usize;
        let reach = window.caret.get().expect("a caret")[2] as usize;
        let underlined = || {
            let picture = window.picture.borrow();
            (bottom - 4..bottom + 4).any(|row| {
                let row = &picture[row * 400 * 4..][16..400];
                let dark = row.chunks(4).filter(|p| p[0] < 60).count();
                (20..=reach).contains(&dark)
            })
        };
        assert!(underlined());
        ime(s, w, Ime::Commit("mmm".into()));
        s.until("no line", || !underlined());
    });
}
