//! What the renderer asks of Windows.
#![allow(unsafe_code)]

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use krate_native_platform::backend::win32::{Desk, Hwnd, dialogs, system};
use krate_native_platform::badge::BadgeChange;
use krate_native_platform::chrome::{Feature, JumpTask};
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::power::{Awake, Sample};
use krate_native_platform::screen::Display;
use krate_native_platform::shortcut::Shortcut;
use krate_native_platform::theme::{Appearance, Source};
use krate_native_platform::tray::TrayIcon;
use krate_native_platform::{Options, Result, WindowRef, probe as report};
use krate_native_renderer::window::{
    App, Loop, OsWindow, Surface, SurfaceKind, SystemDialogs, Toolkit, Waker, WindowSpec,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use super::hub::{Ears, Hub, later, wake_up};
use super::surface;
use super::window::{WinWindow, on_message};

/// A window can be opened in every session, also in one nobody looks at.
pub fn probe() -> report::Display {
    report::Display {
        available: true,
        detail: "Win32".into(),
    }
}

pub fn start(options: &Options) -> Result<Box<dyn Loop>> {
    start_with(options, Graphics::Gdi)
}

pub(super) enum Graphics {
    Gdi,
    #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
    Gpui(gpui_renderer_d3d11::D3D11Session),
}

pub(super) fn start_with(options: &Options, graphics: Graphics) -> Result<Box<dyn Loop>> {
    super::text::apply();
    let hub = Hub::new();
    let icon = options.icon.as_deref();
    let desk = Desk::new(&options.app_id, icon, Some(on_message), Box::new(Ears))?;
    surface::register_classes()?;
    desk.listen();
    hub.set_desk(desk);
    Ok(Box::new(WinLoop(Rc::new(Kit { hub, graphics }))))
}

struct Kit {
    graphics: Graphics,
    hub: Rc<Hub>,
}

fn hwnd(window: &dyn OsWindow) -> HWND {
    HWND(window.handle() as usize as *mut _)
}

/// Runs a dialog of the system on a thread of its own. Its loop would stop the
/// pages if it ran here. The window it belongs to takes no input meanwhile.
fn beside<T: Send + 'static>(
    name: &str,
    parent: Option<&dyn OsWindow>,
    answer: Answer<T>,
    ask: impl FnOnce(Option<Hwnd>) -> T + Send + 'static,
) {
    let parent = parent.map(|w| w.handle());
    let run = move || {
        // SAFETY: the thread is new. The dialogs need an apartment of their own.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let parent = parent.map(|w| Hwnd(HWND(w as usize as *mut _)));
        let said = ask(parent);
        if com.is_ok() {
            // SAFETY: goes with the call above.
            unsafe { CoUninitialize() };
        }
        later(move || answer(said));
    };
    // Without the thread the answer is dropped, which whoever waits hears.
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(run) {
        eprintln!("krate: no thread for a dialog: {e}");
    }
}

impl Toolkit for Kit {
    fn waker(&self) -> Waker {
        Arc::new(wake_up)
    }

    fn open(&self, id: WindowRef, spec: &WindowSpec<'_>) -> Result<Rc<dyn OsWindow>> {
        Ok(WinWindow::open(&self.hub, id, spec, &self.graphics)?)
    }

    fn surface(
        &self,
        kind: SurfaceKind,
        owner: Option<&dyn OsWindow>,
        at: Rect,
        title: &str,
    ) -> Option<Rc<dyn Surface>> {
        match surface::open(&self.hub, kind, owner.map(hwnd), at, title) {
            Ok(shown) => Some(shown),
            Err(e) => {
                eprintln!("krate: a menu or dialog could not be opened: {e}");
                None
            }
        }
    }

    fn wait(&self, app: &dyn App, limit: Duration) {
        for (surface, event) in self.hub.wait(limit) {
            app.surface(surface, event);
        }
    }

    fn displays(&self) -> Result<Vec<Display>> {
        system::displays()
    }

    fn work_area(&self, x: i32, y: i32) -> Rect {
        let all = system::displays().unwrap_or_default();
        let at = |d: &&Display| x >= d.x && y >= d.y && x < d.x + d.width && y < d.y + d.height;
        let found = all.iter().find(at).or(all.first());
        found.map_or(Rect::new(0, 0, 1280, 800), |d| {
            Rect::new(d.work_x, d.work_y, d.work_width, d.work_height)
        })
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: the point is written, or the desktop is another one.
        unsafe { GetCursorPos(&raw mut p) }.ok()?;
        Some((p.x, p.y))
    }

    fn reduced_motion(&self) -> bool {
        system::reduced_motion()
    }

    fn features(&self) -> Vec<Feature> {
        self.hub.desk().chrome_features()
    }

    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        self.hub.desk().read_clipboard(format)
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        self.hub.desk().clipboard_formats()
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        self.hub.desk().write_clipboard(&entries)
    }

    fn can_choose_files(&self) -> Result<()> {
        Ok(())
    }

    fn choose_files(
        &self,
        parent: Option<&dyn OsWindow>,
        dialog: &FileDialog,
        answer: Answer<Chosen>,
    ) {
        let dialog = dialog.clone();
        let ask = move |parent| dialogs::files(parent, &dialog);
        beside("krate-files", parent, answer, ask);
    }

    fn dialogs(&self) -> Option<&dyn SystemDialogs> {
        Some(self)
    }

    fn app_features(&self) -> &'static [Feature] {
        &[Feature::JumpList]
    }

    fn appearance(&self) -> Result<Appearance> {
        Ok(system::appearance())
    }

    fn set_theme(&self, source: Source, _: bool) {
        self.hub.desk().follow(source);
    }

    fn ui_font(&self) -> Option<String> {
        system::ui_font()
    }

    fn power(&self) -> Result<Sample> {
        Ok(self.hub.desk().read_power())
    }

    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        system::stay_awake(reason, display)
    }

    fn take_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        self.hub.desk().add_shortcut(name, keys)
    }

    fn give_shortcut(&self, name: &str) {
        self.hub.desk().drop_shortcut(name);
    }

    fn set_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        self.hub.desk().show_tray(icon)
    }

    fn change_badge(&self, change: &BadgeChange) -> Result<()> {
        self.hub.desk().change_taskbar(change)
    }

    fn set_jump_list(&self, tasks: &[JumpTask]) -> Result<()> {
        self.hub.desk().jump_list(tasks)
    }

    fn quit(&self) {
        self.hub.ended.set(true);
        wake_up();
    }
}

impl SystemDialogs for Kit {
    fn message(
        &self,
        over: Option<&dyn OsWindow>,
        dialog: &MessageDialog,
        answer: Answer<Pressed>,
    ) {
        let (dialog, app) = (dialog.clone(), self.hub.desk().app_id.clone());
        let ask = move |parent| dialogs::message(parent, &app, &dialog);
        beside("krate-message", over, answer, ask);
    }

    /// The dialog of Windows has no field for a text, and its loop would hold the
    /// app up while the page waits.
    fn asks(&self) -> bool {
        false
    }

    fn ask(&self, _: &MessageDialog, _: Option<&str>) -> (Pressed, String) {
        (None, String::new())
    }
}

struct WinLoop(Rc<Kit>);

impl Loop for WinLoop {
    fn toolkit(&self) -> Rc<dyn Toolkit> {
        self.0.clone()
    }

    fn run(self: Box<Self>, app: Rc<dyn App>) -> Result<()> {
        self.0.hub.run(app);
        self.0.hub.failure.take().map_or(Ok(()), Err)
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        self.hub.desk().end();
    }
}
