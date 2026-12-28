//! Real windows of Windows, with another thread as the user: it moves the pointer
//! and presses keys as a device does, and looks at the screen.
#![allow(unsafe_code)]

use std::time::{Duration, Instant};

use krate_doc::editing::transfer::{Allowed, Effect};
use krate_doc::{Button, Doc, KeyPress, MOD_CTRL};
use krate_native_platform::chrome::{Look, Overlay, TitleBar};
use krate_native_platform::clipboard::{Entry, FILES, HTML, PNG, TEXT, uri_list};
use krate_native_platform::layout::Rect;
use krate_native_platform::{WindowCommand, WindowState};
use krate_native_renderer::window::*;
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::GlobalSize;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::stage::{self, Heard, Line, PATIENCE, WINDOW};

pub fn run() {
    // A blocked system call (notably DoDragDrop) has no channel timeout.
    std::thread::spawn(|| {
        pause(240_000);
        eprintln!("the Windows GUI test hangs");
        std::process::exit(3);
    });
    if std::env::args().any(|arg| arg == "title-bar") {
        stage::run(|line| {
            let user = User(line);
            let hwnd = user.opens();
            user.draws_its_own_title_bar(hwnd);
            let opaque = Look::default();
            let clear = Look {
                transparent: true,
                ..Look::default()
            };
            user.on_window(move |w| {
                w.set_look(&opaque, &clear)?;
                w.set_look(&clear, &opaque)
            })
            .expect("toggle transparency");
        });
        println!("ok: title bar and transparency transitions");
        return;
    }
    stage::run(|line| User(line).plays());
    println!("ok: windows, input, surfaces, clipboard and drops on Windows");
}

pub(super) fn accepts_files(event: &WindowEvent) -> bool {
    match event {
        WindowEvent::DragOver { types, allowed, .. } => {
            allowed.copy && types.iter().any(|s| s == FILES)
        }
        WindowEvent::DragDrop { data, .. } => data.iter().any(|e| e.format == FILES),
        _ => false,
    }
}

struct User(Line);

impl std::ops::Deref for User {
    type Target = Line;

    fn deref(&self) -> &Line {
        &self.0
    }
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn send(input: INPUT) {
    // SAFETY: the structure is complete.
    let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    assert_eq!(sent, 1, "the system took no input");
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data.cast_unsigned(),
                ..MOUSEINPUT::default()
            },
        },
    });
}

fn point(x: i32, y: i32) {
    // SAFETY: moves the pointer of this session.
    unsafe { SetCursorPos(x, y) }.expect("a pointer");
    // It tells the window only when something moved it.
    mouse(MOUSEEVENTF_MOVE, 0);
}

/// End the system drag even if an assertion or an event wait fails.
struct HeldButton;

impl HeldButton {
    fn press() -> Self {
        mouse(MOUSEEVENTF_LEFTDOWN, 0);
        Self
    }
}

impl Drop for HeldButton {
    fn drop(&mut self) {
        mouse(MOUSEEVENTF_LEFTUP, 0);
    }
}

fn click() {
    mouse(MOUSEEVENTF_LEFTDOWN, 0);
    mouse(MOUSEEVENTF_LEFTUP, 0);
}

fn key(key: VIRTUAL_KEY, up: bool) {
    // SAFETY: only asks. A key without a place would have no `code`.
    let scan = unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_VSC) };
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if [VK_DOWN, VK_UP, VK_LEFT, VK_RIGHT].contains(&key) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    send(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan as u16,
                dwFlags: flags,
                ..KEYBDINPUT::default()
            },
        },
    });
}

fn press(keys: &[VIRTUAL_KEY]) {
    keys.iter().for_each(|k| key(*k, false));
    keys.iter().rev().for_each(|k| key(*k, true));
}

/// A pixel of the screen as `0xRRGGBB`.
fn color(x: i32, y: i32) -> u32 {
    // SAFETY: the context of the screen goes back at once.
    let c = unsafe {
        let dc = GetDC(None);
        let c = GetPixel(dc, x, y);
        ReleaseDC(None, dc);
        c.0
    };
    c.swap_bytes() >> 8
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "never {what}");
        pause(20);
    }
}

impl User {
    fn plays(&self) {
        println!("--- opens");
        let w = self.opens();
        println!("--- points and types");
        self.points_and_types();
        println!("--- uses a menu");
        self.uses_a_menu();
        println!("--- shares the clipboard");
        self.shares_the_clipboard();
        println!("--- drops files");
        self.drops_files();
        println!("--- holds the window");
        self.holds_the_window(w);
        println!("--- draws its own title bar");
        self.draws_its_own_title_bar(w);
        println!("--- controls the window");
        self.controls_the_window();
        #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
        if std::env::args().any(|arg| arg == "gpui") {
            self.reconverts_and_closes(w);
        }
    }

    #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
    fn reconverts_and_closes(&self, w: HWND) {
        use windows::Win32::Foundation::WPARAM;
        use windows::Win32::UI::Input::Ime::{IMR_CONFIRMRECONVERTSTRING, IMR_RECONVERTSTRING};

        self.on_window(|window| {
            window.text_input(Some([50., 50., 1., 16.]));
            window.text_around(Some(&krate_doc::Around {
                text: "a\u{1f600}\u{6f22}b".into(),
                selected: 5..8,
            }));
        });
        let mut buffer = [0u32; 11];
        buffer[0] = std::mem::size_of_val(&buffer) as u32;
        let address = LPARAM(buffer.as_mut_ptr() as isize);
        // SAFETY: both calls are synchronous and in this process. The buffer
        // holds the reconversion header, five UTF-16 units and a terminator.
        let request = |kind: u32| unsafe {
            SendMessageW(
                w,
                WM_IME_REQUEST,
                Some(WPARAM(kind as usize)),
                Some(address),
            )
            .0
        };
        assert_eq!(request(IMR_RECONVERTSTRING), 44);
        assert_eq!(&buffer[..8], &[44, 0, 5, 32, 1, 6, 1, 6]);
        assert_eq!(request(IMR_CONFIRMRECONVERTSTRING), 1);
        let select = Heard::Window(WindowEvent::Ime(Ime::Select(5..8)));
        self.hears("the IME selection", |event| *event == select);
        self.on_window(|window| {
            window.text_around(None);
            window.text_input(None);
        });
        // SAFETY: this is the test's own live top-level window.
        unsafe { SendMessageW(w, WM_CLOSE, None, None) };
        self.hears("close", |event| {
            *event == Heard::Window(WindowEvent::CloseRequested)
        });
        self.on_app(|app| drop(app.window.take()));
        // SAFETY: only tests the handle, which is no longer owned.
        until("the GPUI window is destroyed", || {
            !unsafe { IsWindow(Some(w)) }.as_bool()
        });
        println!("ok: IME reconversion, close request and GPUI window destruction");
    }

    fn on_window<T: Send + 'static>(
        &self,
        job: impl FnOnce(&dyn OsWindow) -> T + Send + 'static,
    ) -> T {
        self.on_app(|app| {
            let window = app.window.borrow().clone().expect("a window");
            job(&*window)
        })
    }

    fn origin(&self) -> (i32, i32) {
        self.on_window(|w| w.origin().expect("a place"))
    }

    fn state(&self) -> WindowState {
        self.on_window(|w| w.state())
    }

    fn opens(&self) -> HWND {
        let handle = self.on_app(|app| {
            let spec = WindowSpec {
                title: "Soft",
                width: 300,
                height: 200,
                resizable: true,
                decorated: true,
                offscreen: false,
                icon: None,
            };
            let window = app.kit.open(WINDOW, &spec).expect("a window");
            app.window.replace(Some(window.clone()));
            window.show();
            window.command(&WindowCommand::SetAlwaysOnTop(true));
            window.command(&WindowCommand::SetPosition(200, 150));
            window.handle()
        });
        let shown = Heard::Window(WindowEvent::Visible(true));
        self.hears("the window", |h| *h == shown);
        pause(500);
        let (x, y) = self.origin();
        // A press brings it to the front when another program was there.
        point(x + 200, y + 100);
        click();
        until("focused", || self.state().focused);
        until("drawn", || color(x + 20, y + 20) == 0x00_ff00);
        assert_eq!(color(x + 280, y + 180), 0xff_0000);
        let drawn = self.on_app(|app| app.drawn.get());
        pause(300);
        assert_eq!(self.on_app(|app| app.drawn.get()), drawn, "it rests");
        HWND(handle as usize as *mut _)
    }

    fn points_and_types(&self) {
        let (ox, oy) = self.origin();
        point(ox + 40, oy + 50);
        let at = |x, y| WindowEvent::Move { x, y, mods: 0 };
        self.hears("the pointer", |h| *h == Heard::Window(at(40.0, 50.0)));
        click();
        let (button, mods) = (Button::Main, 0);
        for event in [
            WindowEvent::Down { button, mods },
            WindowEvent::Up { button, mods },
        ] {
            let want = Heard::Window(event);
            self.hears("the button", |h| *h == want);
        }
        mouse(MOUSEEVENTF_WHEEL, -120);
        self.hears(
            "the wheel",
            |h| matches!(h, Heard::Window(WindowEvent::Wheel { dy, lines: true, .. }) if *dy > 0.0),
        );
        mouse(MOUSEEVENTF_WHEEL, -30);
        self.hears(
            "a touchpad",
            |h| matches!(h, Heard::Window(WindowEvent::Wheel { dy, lines: false, .. }) if *dy > 0.0),
        );
        for (keys, place, name, held) in [
            (&[VK_CONTROL, VK_K][..], "KeyK", "k", MOD_CTRL),
            (&[VK_DOWN][..], "ArrowDown", "ArrowDown", 0),
            (&[VK_A][..], "KeyA", "a", 0),
        ] {
            press(keys);
            let want = Heard::Window(WindowEvent::Press(KeyPress {
                key: name.into(),
                code: place,
                mods: held,
                ..KeyPress::default()
            }));
            self.hears(name, |h| *h == want);
        }
    }

    /// A surface has the pointer and the keys of the window, and the window does not
    /// take that for a change of the focus.
    fn uses_a_menu(&self) {
        let (ox, oy) = self.origin();
        let grabbed = self.on_app(move |app| {
            let window = app.window.borrow().clone().expect("a window");
            let at = Rect::new(ox + 60, oy + 60, 80, 40);
            let surface = app.kit.surface(SurfaceKind::Menu, Some(&*window), at, "");
            let surface = surface.expect("a surface");
            let mut options = krate_doc::Options::new("", "menu.html");
            options.viewport = (80, 40);
            let html = "<body style='margin:0;background:#0000ff'>";
            surface.put(&Doc::load(html, &options).render_viewport());
            assert_eq!(surface.origin(), Some((ox + 60, oy + 60)));
            let grabbed = surface.grab();
            app.surface.replace(Some(surface));
            grabbed
        });
        assert!(grabbed);
        until("the menu is drawn", || {
            color(ox + 100, oy + 80) == 0x00_00ff
        });
        point(ox + 5, oy + 5);
        let want = Heard::Surface(SurfaceEvent::Move(ox + 5, oy + 5));
        self.hears("the pointer beside the menu", |h| *h == want);
        press(&[VK_RETURN]);
        let want = Heard::Surface(SurfaceEvent::Key("Enter".into(), 0));
        self.hears("a key in the menu", |h| *h == want);
        self.on_app(|app| {
            let surface = app.surface.take().expect("the menu");
            surface.ungrab();
        });
        press(&[VK_B]);
        let mut focus = false;
        self.hears("a key after the menu", |h| {
            focus |= matches!(h, Heard::Window(WindowEvent::Focus(_)));
            matches!(h, Heard::Window(WindowEvent::Press(press)) if press.key == "b")
        });
        assert!(!focus, "a menu is no change of the focus");
        until("the window is whole again", || {
            color(ox + 100, oy + 80) == 0x00_ff00
        });
    }

    fn shares_the_clipboard(&self) {
        let mut options = krate_doc::Options::new("", "image.html");
        options.viewport = (3, 2);
        let image = Doc::load("<body style='background:#102030'>", &options).render_viewport();
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, image.width, image.height);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().expect("a header");
        writer.write_image_data(&image.rgba).expect("the pixels");
        writer.finish().expect("an image");
        let entries = vec![
            Entry::new(TEXT, "gr\u{fc}n"),
            Entry::new(HTML, "<b>x</b>"),
            Entry::new(PNG, png.clone()),
        ];
        self.on_app(|app| app.kit.write_clipboard(entries))
            .expect("written");
        for (format, want) in [
            (TEXT, "gr\u{fc}n".as_bytes()),
            (HTML, b"<b>x</b>"),
            (PNG, &png),
        ] {
            let read = self.on_app(move |app| app.kit.read_clipboard(format));
            let read = read.expect("read").expect("something");
            assert_eq!(&read[..], want, "{format}");
        }
        // The bitmap is made when this thread, as another program, asks for it.
        // SAFETY: the clipboard is open while its data is looked at.
        let size = unsafe {
            OpenClipboard(None).expect("the clipboard");
            let bitmap = GetClipboardData(17).map(|h| GlobalSize(HGLOBAL(h.0)));
            CloseClipboard().expect("closed");
            bitmap.expect("a promised bitmap")
        };
        assert!(size >= 124 + 3 * 2 * 4, "{size}");
        self.on_app(|app| app.kit.write_clipboard(Vec::new()))
            .expect("emptied");
        let empty = self.on_app(|app| app.kit.read_clipboard(TEXT));
        assert_eq!(empty, Ok(None));
    }

    fn drops_files(&self) {
        let files = vec![std::env::current_exe().expect("this program")];
        let offer = Entry::new(FILES, uri_list(&files));
        let clipboard = offer.clone();
        self.on_app(|app| app.kit.write_clipboard(vec![clipboard]))
            .expect("written");
        let read = self.on_app(|app| app.kit.read_clipboard(FILES));
        assert_eq!(read.expect("read"), Some(offer.data.clone()));

        // The app owns both sides of the real OLE drag. Leave this thread
        // free to move and release the pointer while DoDragDrop is running.
        let (ox, oy) = self.origin();
        point(ox + 40, oy + 50);
        let held = HeldButton::press();
        self.hears("the drag press", |h| {
            matches!(
                h,
                Heard::Window(WindowEvent::Down {
                    button: Button::Main,
                    ..
                })
            )
        });
        println!("  starting the file drag");
        assert!(self.on_window(move |w| w.start_drag(DragSource {
            entries: vec![offer],
            allowed: Allowed::named("copy").expect("a copy"),
            image: None,
            hot: (0, 0),
        })));
        point(ox + 120, oy + 90);
        self.hears("the file offer at the destination", |h| {
            matches!(h, Heard::Window(e @ WindowEvent::DragOver { x, y, .. })
                if (*x, *y) == (120.0, 90.0) && accepts_files(e))
        });
        println!("  releasing over the accepted file offer");
        drop(held);
        let heard = self.hears("the drop", |h| {
            matches!(h, Heard::Window(WindowEvent::DragDrop { .. }))
        });
        let Heard::Window(WindowEvent::DragDrop { x, y, data, .. }) = heard else {
            unreachable!()
        };
        assert_eq!((x, y), (120.0, 90.0));
        assert!(
            data.contains(&Entry::new(FILES, uri_list(&files))),
            "{data:?}"
        );
        self.hears("the completed copy", |h| {
            *h == Heard::Window(WindowEvent::DragDone(Effect::Copy))
        });
    }

    /// Windows runs a loop of its own while the title bar is held. The page goes on.
    fn holds_the_window(&self, _: HWND) {
        let before = self.on_window(|w| w.outer());
        let (x, y) = (before.x + 60, before.y + 12);
        point(x, y);
        let held = HeldButton::press();
        pause(100);
        for step in 1..=10 {
            point(x + step * 5, y + step * 3);
            pause(20);
        }
        let drawn = self.on_app(|app| {
            let window = app.window.borrow().clone().expect("a window");
            window.redraw();
            app.drawn.get()
        });
        until("drawn while it is held", || {
            self.on_app(|app| app.drawn.get()) > drawn
        });
        drop(held);
        until("moved", || {
            let now = self.on_window(|w| w.outer());
            now.x > before.x + 20 && now.y > before.y + 10
        });
    }

    fn draws_its_own_title_bar(&self, w: HWND) {
        let look = |title_bar| Look {
            title_bar,
            overlay: (title_bar == TitleBar::Hidden).then(Overlay::default),
            ..Look::default()
        };
        let (native, hidden) = (look(TitleBar::Native), look(TitleBar::Hidden));
        let (from, to) = (native.clone(), hidden.clone());
        self.on_window(move |w| w.set_look(&from, &to))
            .expect("a look");
        pause(300);
        let (outer, (_, top)) = (self.on_window(|w| w.outer()), self.origin());
        assert_eq!(top, outer.y, "the page has the space of the title bar");
        let hit = |x: i32, y: i32| {
            let at = (x & 0xffff) | (y & 0xffff) << 16;
            // SAFETY: the window answers on its own thread.
            unsafe { SendMessageW(w, WM_NCHITTEST, None, Some(LPARAM(at as isize))) }.0 as u32
        };
        assert_eq!(hit(outer.x + 2, outer.y + 1), HTTOPLEFT);
        assert_eq!(hit(outer.x + outer.width / 2, outer.y + 1), HTTOP);
        assert_eq!(hit(outer.x + 40, outer.y + 20), HTCLIENT);
        let mut r = RECT::default();
        // SAFETY: the rectangle has the size given.
        unsafe {
            let to = (&raw mut r).cast();
            let size = size_of::<RECT>() as u32;
            DwmGetWindowAttribute(w, DWMWA_CAPTION_BUTTON_BOUNDS, to, size).expect("the buttons");
        }
        // Three buttons; the one in the middle offers the layouts of Windows 11.
        let middle = outer.x + (r.left + r.right) / 2;
        let y = outer.y + (r.top + r.bottom) / 2;
        assert_eq!(hit(middle, y), HTMAXBUTTON, "{r:?}");
        self.on_window(move |w| w.set_look(&hidden, &native))
            .expect("a look");
        pause(200);
        assert!(self.origin().1 > self.on_window(|w| w.outer()).y + 10);
    }

    fn controls_the_window(&self) {
        let tell = |command: WindowCommand| self.on_window(move |w| w.command(&command));
        tell(WindowCommand::SetTitle("Weich \u{fc}".into()));
        until("renamed", || self.state().title == "Weich \u{fc}");
        tell(WindowCommand::SetSize(420, 260));
        until("sized", || {
            let s = self.state();
            (s.width, s.height) == (420, 260)
        });
        let (x, y) = self.origin();
        until("drawn in its new size", || {
            color(x + 100, y + 250) == 0x00_ff00 && color(x + 410, y + 250) == 0xff_0000
        });
        self.on_window(|w| w.set_min_size(300, 200));
        tell(WindowCommand::Maximize);
        until("maximized", || self.state().maximized);
        tell(WindowCommand::Restore);
        until("restored", || {
            !self.state().maximized && self.state().width == 420
        });
        tell(WindowCommand::SetFullscreen(true));
        until("full", || self.state().fullscreen);
        tell(WindowCommand::SetFullscreen(false));
        until("a window again", || self.state().width == 420);
        tell(WindowCommand::Minimize);
        until("minimized", || self.state().minimized);
        let hidden = Heard::Window(WindowEvent::Visible(false));
        self.hears("that it is hidden", |h| *h == hidden);
        tell(WindowCommand::Restore);
        until("back", || self.state().visible && !self.state().minimized);
        tell(WindowCommand::Hide);
        until("hidden", || !self.state().visible);
        tell(WindowCommand::Show);
        until("shown", || self.state().visible);
        let displays = self.on_app(|app| app.kit.displays()).expect("displays");
        assert!(displays[0].primary && displays[0].width > 0, "{displays:?}");
        assert!(self.on_app(|app| app.kit.ui_font()).is_some());
        assert!(self.on_app(|app| app.kit.appearance()).is_ok());
    }
}
