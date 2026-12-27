//! Pages: loading, scripts, requests, search, pictures, and coming back.

use std::sync::mpsc::channel;
use std::time::Duration;

use krate_native_platform::clipboard::TEXT;
use krate_native_platform::layout::Placement;
use krate_native_platform::menu::PageCommand;
use krate_native_platform::page::FindOptions;
use krate_native_platform::theme::Source;
use krate_doc::Button;
use krate_native_platform::{ViewOptions, WindowCommand};
use krate_native_renderer::window::WindowEvent;

use crate::paper::{play, play_with};

#[test]
fn minimizing_and_restoring_notify_the_document_once_per_transition() {
    let page = r#"<script>
        const changes = [];
        document.addEventListener('visibilitychange', e => {
            changes.push([document.visibilityState, document.hidden,
                          e.target === document, e.isTrusted, e.bubbles, e.cancelable]);
        });
        </script>"#;
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let state = "[document.visibilityState,document.hidden,changes]";
        s.send(w, WindowEvent::Focus(false));
        assert_eq!(s.query(v, state).as_deref(), Ok(r#"["visible",false,[]]"#));
        s.send(w, WindowEvent::Visible(false));
        s.send(w, WindowEvent::Visible(false));
        assert_eq!(
            s.query(v, state).as_deref(),
            Ok(r#"["hidden",true,[["hidden",true,true,true,true,false]]]"#)
        );
        s.send(w, WindowEvent::Visible(true));
        s.send(w, WindowEvent::Visible(true));
        assert_eq!(
            s.query(v, state).as_deref(),
            Ok(r#"["visible",false,[["hidden",true,true,true,true,false],["visible",false,true,true,true,false]]]"#)
        );
        // A new document starts hidden without a spurious change event.
        s.send(w, WindowEvent::Visible(false));
        s.desktop(move |d| d.navigate(v, "/?next")).expect("navigate");
        s.hears("Navigated v1 /?next");
        assert_eq!(s.query(v, state).as_deref(), Ok(r#"["hidden",true,[]]"#));
        s.send(w, WindowEvent::Visible(true));
        assert_eq!(
            s.query(v, state).as_deref(),
            Ok(r#"["visible",false,[["visible",false,true,true,true,false]]]"#)
        );
    });
}

#[test]
fn a_page_loads_with_its_style_and_talks_to_the_app() {
    let page = r#"<title>One</title><link rel=stylesheet href="/a.css"><p id=out></p><script>
        fetch('/echo', {method: 'POST', body: 'hello'}).then(r => r.text()).then(t => { el("out").textContent = t })
        </script>"#;
    let style = "body{background:#204060}";
    play(&[("/one", page), ("/a.css", style)], |s| {
        let (w, v) = s.open("/one?x=1");
        assert_eq!(s.query(v, "document.title").as_deref(), Ok("\"One\""));
        let text = "new Promise(done => { const look = () => el('out').textContent ? done(el('out').textContent) : setTimeout(look, 5); look() })";
        assert_eq!(s.query(v, text).as_deref(), Ok("\"hello\""));
        assert!(s.ever("GET /a.css v1") && s.ever("POST /echo v1 hello"));
        s.until("the color", || s.color(w, 200, 250) == [0x20, 0x40, 0x60]);
        let path = s.desktop(move |d| d.view_path(v));
        assert_eq!(path.as_deref(), Ok("/one?x=1"));
    });
}

#[test]
fn a_document_is_drawn_before_its_deferred_scripts_run() {
    let page = r#"<body style="background:#204060"><script>document.body.style.height = '200px'</script>
        <script type=module>document.body.style.background = '#602040'</script>"#;
    play(&[("/", page)], |s| {
        let (w, _) = s.open("/");
        assert_eq!(s.color(w, 200, 150), [0x20, 0x40, 0x60]);
        s.until("the scripts", || s.color(w, 200, 150) == [0x60, 0x20, 0x40]);
    });
}

#[test]
fn queries_await_and_tell_errors() {
    play(&[("/", "<p>x</p>")], |s| {
        let (_, v) = s.open("/");
        for (js, want) in [
            ("1 + 1 // two", Ok("2")),
            ("{a: 1}", Ok(r#"{"a":1}"#)),
            ("undefined", Ok("null")),
            (
                "new Promise(done => setTimeout(() => done('late'), 20))",
                Ok("\"late\""),
            ),
            ("null.x", Err("TypeError")),
            (
                "Promise.reject(new RangeError('far'))",
                Err("RangeError: far"),
            ),
        ] {
            match (s.query(v, js), want) {
                (Ok(got), Ok(want)) => assert_eq!(got, want, "{js}"),
                (Err(got), Err(want)) => assert!(got.contains(want), "{js}: {got}"),
                (got, _) => panic!("{js}: {got:?}"),
            }
        }
    });
}

#[test]
fn a_page_that_leaves_ends_what_it_asked_for() {
    let page = r#"<script>fetch('/ticks').then(async r => {
        for (const reader = r.body.getReader();;) { const {value} = await reader.read(); globalThis.seen = value.length } })</script>"#;
    play(&[("/", page), ("/two", "<title>Two</title>")], |s| {
        let (_, v) = s.open("/");
        s.until("a part", || {
            s.query(v, "globalThis.seen > 0").as_deref() == Ok("true")
        });
        let (tx, rx) = channel();
        s.desktop(move |d| {
            d.query(
                v,
                "new Promise(() => {})",
                Box::new(move |a| drop(tx.send(a))),
            )?;
            // Through a redirect of the app.
            d.navigate(v, "/moved")
        })
        .expect("on its way");
        s.until("the next page", || s.logged("Navigated v1 /two"));
        s.until("the end of the stream", || s.logged("ticks ended"));
        let left = rx.recv_timeout(Duration::from_secs(1)).expect("an answer");
        assert!(left.expect_err("gone").contains("unloaded"));
    });
}

#[test]
fn links_out_of_the_app_are_told_and_not_followed() {
    let page = "<a id=out href='https://example.com/x'>out</a> <a id=in href='/two'>in</a>";
    play(&[("/", page), ("/two", "<title>Two</title>")], |s| {
        let (_, v) = s.open("/");
        s.query(v, "document.querySelector('#out').click()")
            .expect("clicked");
        s.hears("NavigationBlocked { view: ViewRef(1), url: \"https://example.com/x\" }");
        s.query(v, "document.querySelector('#in').click()")
            .expect("clicked");
        s.hears("Navigated v1 /two");
        s.query(v, "history.back()").expect("back");
        s.hears("Navigated v1 /");
        // `window.close()` closes the window of its first view.
        s.desktop(move |d| d.eval(v, "window.close()"))
            .expect("closed");
        s.hears("Closed w1");
    });
}

#[test]
fn text_is_found_and_the_page_zoomed_and_drawn() {
    let page = "<p>cat Cat cat</p><div style='height:900px'></div>";
    play(&[("/", page)], |s| {
        let (_, v) = s.open("/");
        s.desktop(move |d| d.find(v, "cat", FindOptions::default()))
            .expect("found");
        s.hears("matches: 3, active: 1");
        let next = FindOptions {
            go_on: true,
            ..FindOptions::default()
        };
        s.desktop(move |d| d.find(v, "cat", next)).expect("found");
        s.hears("matches: 3, active: 2");
        s.desktop(move |d| d.stop_find(v)).expect("stopped");

        s.desktop(move |d| d.set_zoom(v, 2.0)).expect("zoomed");
        assert_eq!(s.desktop(move |d| d.zoom(v)), Ok(2.0));
        assert_eq!(s.query(v, "innerWidth").as_deref(), Ok("200"));
        s.desktop(move |d| d.set_zoom(v, 1.0)).expect("zoomed");

        for (whole, tall) in [(false, 300), (true, 952)] {
            let (tx, rx) = channel();
            s.desktop(move |d| d.capture(v, whole, Box::new(move |p| drop(tx.send(p)))))
                .expect("a picture");
            let got = std::cell::Cell::new(None);
            s.until("a picture", || {
                got.set(rx.try_recv().ok());
                let picture = got.take();
                let there = picture.is_some();
                got.set(picture);
                there
            });
            let picture = got.take().expect("one").expect("a picture");
            assert_eq!((picture.width, picture.height), (400, tall));
        }
        let missing = s.desktop(move |d| d.print(v)).expect_err("no printer");
        assert_eq!(missing.to_string(), "printing is not supported here");
    });
}

#[test]
fn a_released_window_comes_back_where_it_was() {
    let page = "<div style='height:2000px'>tall</div>";
    play_with(true, &[("/", page), ("/two", page)], |s| {
        let (w, v) = s.open("/");
        s.query(v, "history.pushState(null, '', '/two?a=1')")
            .expect("pushed");
        s.query(v, "scrollTo(0, 500)").expect("scrolled");
        s.desktop(move |d| d.control(w, WindowCommand::Close))
            .expect("closed");
        s.hears("Released w1");
        s.desktop(move |d| d.control(w, WindowCommand::Show))
            .expect("shown");
        s.hears("Navigated v1 /two?a=1");
        s.until("the scroll", || {
            s.query(v, "scrollY").as_deref() == Ok("500")
        });
    });
}

#[test]
fn views_share_storage_but_not_pages() {
    play(
        &[("/", "<p>a</p>"), ("/side", "<title>Side</title>")],
        |s| {
            let (w, first) = s.open("/");
            s.query(first, "localStorage.setItem('k', 'v')")
                .expect("kept");
            let options = ViewOptions {
                path: "/side".into(),
                beside: first,
                at: Placement::default(),
                remote: None,
            };
            let side = s.desktop(move |d| d.add_view(w, options)).expect("a view");
            s.hears("Navigated v2 /side");
            assert_eq!(
                s.query(side, "localStorage.getItem('k')").as_deref(),
                Ok("\"v\"")
            );
            assert_eq!(s.query(first, "document.title").as_deref(), Ok("\"\""));
            // 394 pixels next to a divider of 6.
            assert_eq!(s.query(first, "innerWidth").as_deref(), Ok("197"));
            s.desktop(move |d| d.remove_view(side)).expect("removed");
            assert_eq!(s.query(first, "innerWidth").as_deref(), Ok("400"));
        },
    );
}

#[test]
fn the_theme_of_the_system_reaches_the_pages() {
    let page = "<style>@media (prefers-color-scheme: dark) { body { background: #000 } }</style>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        s.until("light", || s.color(w, 9, 9) == [255; 3]);
        s.desktop(|d| d.set_theme(Source::System, true))
            .expect("dark");
        s.until("dark", || s.color(w, 9, 9) == [0; 3]);
        let js = "matchMedia('(prefers-color-scheme: dark)').matches";
        assert_eq!(s.query(v, js).as_deref(), Ok("true"));
    });
}

#[test]
fn a_dialog_of_a_page_holds_only_the_page_up() {
    use krate_native_renderer::window::SurfaceEvent as E;
    play(&[("/", "<p>a</p>"), ("/two", "<p>b</p>")], |s| {
        let (_, v) = s.open("/");
        let keys = |keys: &[&str]| {
            let keys = keys.iter().map(|k| E::Key((*k).into(), 0));
            s.kit.replies.borrow_mut().extend(keys);
        };
        keys(&["Enter"]);
        assert_eq!(s.query(v, "confirm('sure?')").as_deref(), Ok("true"));
        keys(&["Tab", "Enter"]);
        assert_eq!(s.query(v, "confirm('sure?')").as_deref(), Ok("false"));
        keys(&["a", "b", "Enter"]);
        assert_eq!(
            s.query(v, "prompt('name?', 'old')").as_deref(),
            Ok("\"ab\"")
        );
        keys(&["Escape"]);
        assert_eq!(s.query(v, "prompt('name?')").as_deref(), Ok("null"));
        assert!(s.kit.shown().is_empty());

        // Another window opens while this page waits, and the page is asked for
        // something meanwhile.
        s.handle.post(move |d| {
            d.eval(v, "globalThis.first = confirm('wait')")
                .expect("asked");
        });
        s.handle.post(move |d| {
            d.eval(v, "globalThis.second = true").expect("queued");
            let options = krate_native_platform::WindowOptions {
                path: "/two".into(),
                ..Default::default()
            };
            d.open_window(options).expect("a window");
        });
        let handle = s.handle.clone();
        s.handle.post(move |_| handle.post(|_| ()));
        let answered = std::cell::Cell::new(false);
        // The answer comes only after the jobs: the queue of keys is empty now.
        std::thread::scope(|_| {
            s.kit
                .replies
                .borrow_mut()
                .extend([E::Paint, E::Paint, E::Key("Enter".into(), 0)]);
            s.until("the other page", || {
                answered.set(true);
                s.logged("Navigated v2 /two")
            });
        });
        let both = s.query(v, "[globalThis.first, globalThis.second]");
        assert_eq!(both.as_deref(), Ok("[true,true]"));
    });
}

#[test]
fn a_page_does_what_a_menu_asks() {
    let page = "<input id=i value=word autofocus>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        s.query(v, "el('i').focus()").expect("focused");
        let ask = |command: PageCommand| s.desktop(move |d| d.page_command(w, command));
        ask(PageCommand::SelectAll).expect("selected");
        ask(PageCommand::Cut).expect("cut");
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"\""));
        ask(PageCommand::Paste).expect("pasted");
        ask(PageCommand::Paste).expect("pasted");
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"wordword\""));
        ask(PageCommand::Undo).expect("undone");
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"word\""));
        ask(PageCommand::Undo).expect("undone");
        ask(PageCommand::Undo).expect("undone");
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"word\""));
        ask(PageCommand::Redo).expect("done again");
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"\""));
        let inspect = ask(PageCommand::Inspect).expect_err("no inspector");
        assert!(inspect.to_string().contains("not supported"), "{inspect}");
        s.send(w, WindowEvent::CloseRequested);
        s.hears("Closed w1");
    });
}

#[test]
fn an_offscreen_window_is_only_for_pictures() {
    play(&[("/", "<body style='background:#00f'>")], |s| {
        let options = krate_native_platform::WindowOptions {
            width: 50,
            height: 40,
            path: "/".into(),
            offscreen: true,
            ..Default::default()
        };
        // Before its page is there: the picture waits for it.
        let (tx, rx) = channel();
        s.desktop(move |d| {
            let (_, v) = d.open_window(options)?;
            d.capture(v, false, Box::new(move |p| drop(tx.send(p))))
        })
        .expect("a window");
        let got = std::cell::RefCell::new(None);
        s.until("a picture", || {
            if let Ok(picture) = rx.try_recv() {
                got.replace(Some(picture));
            }
            got.borrow().is_some()
        });
        let picture = got.take().expect("one").expect("a picture");
        assert_eq!((picture.width, picture.height), (50, 40));
        assert!(s.windows()[0].log.borrow().is_empty(), "never shown");
    });
}

/// Work of a page that changes nothing makes no picture, and work that does
/// makes one.
#[test]
fn only_what_changes_is_drawn() {
    let page = r#"<p id=out>a</p><input id=i><div id=tall style='height:2000px'></div><script>
        globalThis.ticks = 0; globalThis.frames = 0;
        setInterval(() => { ticks++; el('out').getBoundingClientRect() }, 2);
        const frame = () => { frames++; if (globalThis.loop) requestAnimationFrame(frame) };
        new IntersectionObserver(() => {}).observe(el('out'));
        </script>"#;
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let window = s.windows().into_iter().find(|x| x.id == w).expect("window");
        let ran = |what: &str, n: u32| {
            let from: u32 = s.query(v, what).expect("count").parse().expect("number");
            s.until("more of it", || {
                s.query(v, what).expect("count").parse::<u32>().expect("number") > from + n
            });
        };
        ran("ticks", 20);
        let before = window.pictures.get();
        ran("ticks", 30);
        assert_eq!(window.pictures.get(), before, "a timer");
        s.query(v, "(globalThis.loop = 1, requestAnimationFrame(frame), 1)").expect("loop");
        ran("frames", 10);
        assert_eq!(window.pictures.get(), before, "animation callbacks");

        for change in [
            "el('out').textContent = 'b'",
            "el('out').style.color = 'red'",
            "el('i').value = 'typed'",
            "el('i').focus()",
            "scrollTo(0, 50)",
        ] {
            let before = window.pictures.get();
            s.query(v, &format!("({change}, 1)")).expect("change");
            s.until(change, || window.pictures.get() > before);
            ran("frames", 5);
        }
    });
}

/// Replacing one route can leave a whole detached tree even after a single paint.
#[cfg(feature = "script")]
#[test]
fn a_quiet_route_releases_its_old_tree_without_another_picture() {
    play(&[("/", "<main>old</main>")], |s| {
        let (w, v) = s.open("/");
        let window = s.windows().into_iter().find(|x| x.id == w).expect("window");
        s.until("initial cleanup", || window.rests.get() == 1);
        let change = "(() => {
            const old = document.querySelector('main');
            globalThis.previous = new WeakRef(old);
            old.cycle = old;
            old.remove();
            history.pushState(null, '', '/next');
            document.body.style.background = '#204060';
        })()";
        s.query(v, change).expect("route");
        s.until("new picture", || s.color(w, 200, 150) == [0x20, 0x40, 0x60]);
        let pictures = window.pictures.get();
        let gone = "previous.deref() === undefined";
        assert_eq!(s.query(v, gone).as_deref(), Ok("false"));
        s.until("route cleanup", || window.rests.get() == 2);
        assert_eq!(s.query(v, gone).as_deref(), Ok("true"));
        assert_eq!(window.pictures.get(), pictures);
        assert_eq!(s.color(w, 200, 150), [0x20, 0x40, 0x60]);
    });
}

/// Tiles that a page was scrolled past are let go once it stands still, not while
/// it moves.
#[test]
fn a_window_that_stands_still_is_at_rest() {
    let page = "<div style='height:9000px'></div><script>
        globalThis.n = 0; const step = () => { scrollTo(0, ++n * 20); if (n < 60) requestAnimationFrame(step) }</script>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let window = s.windows().into_iter().find(|x| x.id == w).expect("window");
        // The page itself comes to rest after it was loaded.
        s.until("the load", || window.rests.get() == 1);
        s.query(v, "(requestAnimationFrame(step), 1)")
            .expect("steps");
        s.until("the steps", || s.query(v, "n").is_ok_and(|n| n == "60"));
        assert_eq!(window.rests.get(), 1, "while it moved");
        s.until("the rest", || window.rests.get() == 2);
    });
}

/// The "Copy page" button of the docs theme: a form whose submit fetches the text and
/// hands the clipboard an item that is still to come.
#[test]
fn a_page_is_copied_as_the_docs_theme_does_it() {
    let page = r#"<style>body{margin:0} form{margin:0;height:40px} button{width:200px;height:40px}</style>
        <form action="/page.md"><button id=now>Copy page</button></form>
        <form action="/late.md"><button id=late>Copy page</button></form>
        <form action="/none.md"><button id=none>Copy page</button></form>
        <p id=out role=status></p>
        <script>
        for (const form of document.forms) form.addEventListener('submit', async (e) => {
            const clipboard = navigator.clipboard;
            if (!clipboard) return;
            e.preventDefault();
            const text = fetch(form.action).then((r) => {
                if (!r.ok) throw new Error(String(r.status));
                return r.text();
            });
            let next = 'Page copied as Markdown';
            try {
                const item = new ClipboardItem({ 'text/plain': text.then((t) => new Blob([t], { type: 'text/plain' })) });
                await clipboard.write([item]).catch(async () => clipboard.writeText(await text));
            } catch {
                next = 'The page could not be copied';
            }
            el('out').textContent = next;
        });
        </script>"#;
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let copy = |button: &str, said: &str, held: &str| {
            s.query(v, "el('out').textContent = ''").expect("cleared");
            let at = s.middle(v, button);
            s.click(w, at, Button::Main);
            let want = format!("\"{said}\"");
            s.until(said, || {
                s.query(v, "el('out').textContent").as_deref() == Ok(&want)
            });
            let (tx, rx) = channel();
            s.desktop(move |d| {
                d.read_clipboard(TEXT, Box::new(move |found| drop(tx.send(found))))
            })
            .expect("asked");
            let found = rx.recv_timeout(Duration::from_secs(5)).expect("an answer");
            assert_eq!(found.as_deref(), Some(held.as_bytes()), "{button}");
        };
        copy("#now", "Page copied as Markdown", "# Copied page");
        copy("#late", "Page copied as Markdown", "# Late");
        // What cannot be fetched leaves the clipboard as it was.
        copy("#none", "The page could not be copied", "# Late");
    });
}

/// A closing animation takes its element away, also in a window that draws
/// no pictures.
#[test]
fn an_animation_tells_its_end_in_a_window_nobody_sees() {
    let page = r#"<style>@keyframes out { to { opacity: 0 } } .closing { animation: out .05s forwards }</style>
        <p id=menu>menu</p><script>
        setTimeout(() => {
          menu.addEventListener('animationend', () => menu.remove());
          menu.className = 'closing';
        }, 20);
        </script>"#;
    play(&[("/", page)], |s| {
        let (_, v) = s.open("/");
        let gone = "new Promise(done => { const look = () => document.getElementById('menu') ? setTimeout(look, 10) : done('gone'); look() })";
        assert_eq!(s.query(v, gone).as_deref(), Ok("\"gone\""));
    });
}
