//! One document of a view: loading, navigation, scripts and input. Nothing here
//! depends on how its window is drawn or where its input comes from.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use krate_doc::ax::{Action, Target};
use krate_doc::editing::transfer::{Allowed, Effect, Format};
use krate_doc::profile::{Phase, logged, mark};
use krate_doc::tiles::Frame;
use krate_doc::{Contact, ContactPhase, 
    Button, CursorIcon, Doc, EditCommand, FontConfig, Generic, KeyPress, MOD_ALT, MOD_CTRL,
    MOD_META, MOD_SHIFT, NodeId, Scheme, Swipe,
};
use krate_native_platform::dialog::Answer;
use krate_native_platform::menu::PageCommand;
use krate_native_platform::page::{MAX_ZOOM, MIN_ZOOM, ZoomKey};
use krate_native_platform::{Error, Queried, Result};

use crate::ime::{Composer, Tell};
use crate::logic::Scripts;
use crate::net::{Loaded, PageNet, Wish, inside};
use crate::script::{Evaluation, Navigation};
use crate::window::Ime;

/// How far an arrow key scrolls.
const LINE: f64 = 40.0;
/// A page key leaves this much of the last screen.
const OVERLAP: f64 = 40.0;

/// How far one step of a wheel scrolls a view of this length. It is what GTK and
/// WebKitGTK do: 86 pixels in a view 800 high, more in a larger one.
fn wheel_step(length: u32) -> f64 {
    f64::from(length).powf(2.0 / 3.0)
}

/// What a page asks of its window. The view acts on it once the page is free.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Redraw,
    Cursor(CursorIcon),
    /// A document took the place of the one before.
    Loaded(u64),
    /// Loads an address of the app, under this number.
    Load(u64, String),
    /// An address outside of the app was asked for.
    Leave(String),
    Close,
    /// An input method has to start over: the page ended what it composed.
    Recompose,
    /// The list of a select.
    Select(NodeId),
    /// The picker of a date or time field.
    Date(NodeId),
    /// The dialog of a file input, and whether it takes several.
    Files(NodeId, bool),
    /// A context menu for an element, at a place in the view.
    Context(NodeId, f32, f32),
    /// The page has begun to drag something that other programs can take.
    Drag(Box<Dragged>),
    /// It was dropped here, or given up.
    DragOver,
    Zoom(ZoomKey),
}

/// What a page drags out of the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Dragged {
    pub formats: Vec<Format>,
    pub allowed: Allowed,
    pub image: Option<krate_doc::Image>,
    /// Where in the image the pointer is, in its pixels.
    pub hot: (i32, i32),
}

enum Asked {
    /// JSON, or what went wrong.
    Query(Answer<Queried>),
    /// Text, empty when it failed.
    Text(Box<dyn FnOnce(String)>),
}

impl Asked {
    fn answer(self, value: Queried) {
        match self {
            Self::Query(answer) => answer(value),
            Self::Text(answer) => {
                let text = value.ok().and_then(|v| serde_json::from_str(&v).ok());
                answer(text.unwrap_or_default());
            }
        }
    }
}

pub struct Page {
    pub doc: Option<Doc>,
    net: Rc<PageNet>,
    script: Scripts,
    fonts: FontConfig,
    /// What the view showed, for a page without scripts. With them the engine
    /// has the history.
    history: Vec<String>,
    at: usize,
    /// The number of the navigation that is under way.
    loading: u64,
    coming: Option<Coming>,
    since: Instant,
    /// The scripts of the document were looked at once.
    ticked: bool,
    /// Pixels of the window, and those of the device for each.
    viewport: (u32, u32),
    scale: f32,
    /// A pixel of the page is this many of the window: the page is laid out in a
    /// viewport of `viewport / zoom`, as browsers do it.
    zoom: f32,
    scheme: Scheme,
    dirty: bool,
    clear: bool,
    /// What the last frame shows, when skipped ones are verified.
    shown: u64,
    asks: Vec<Ask>,
    composer: Composer,
    /// The identity of the current document, or zero before the first load.
    document: u64,
    queries: Vec<(Evaluation, Asked)>,
}

/// How the document that is loading goes into the history.
struct Coming {
    navigation: Option<Navigation>,
    /// The place in `history`, for back and forward.
    to: Option<usize>,
}

/// The scrollbars of the system this runs on.
pub fn scrollbars() -> krate_doc::ScrollbarPlatform {
    let classic = crate::native::core()
        .map_or_else(crate::window::classic_scrollbars_of_system, |c| {
            c.native.toolkit.classic_scrollbars()
        });
    if classic {
        krate_doc::ScrollbarPlatform::Classic
    } else {
        krate_doc::ScrollbarPlatform::Overlay
    }
}

/// The same families as a browser on this machine, for comparisons with one.
pub fn fonts() -> FontConfig {
    let given = std::env::var("KRATE_RENDER_FONTS")
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| FontConfig::parse_map(&text).ok());
    given.unwrap_or_else(|| {
        let own = crate::native::core().and_then(|c| c.native.toolkit.ui_font());
        FontConfig {
            generics: own.into_iter().map(|f| (Generic::SystemUi, f)).collect(),
            ..FontConfig::default()
        }
    })
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

impl Page {
    pub fn new(net: Rc<PageNet>, script: Scripts, scheme: Scheme, scale: f32) -> Self {
        Self {
            clear: false,
            doc: None,
            net,
            script,
            fonts: fonts(),
            history: Vec::new(),
            at: 0,
            loading: 0,
            coming: None,
            since: Instant::now(),
            ticked: false,
            viewport: (1, 1),
            scale,
            zoom: 1.0,
            scheme,
            dirty: true,
            shown: 0,
            asks: Vec::new(),
            composer: Composer::default(),
            document: 0,
            queries: Vec::new(),
        }
    }

    pub fn take_asks(&mut self) -> Vec<Ask> {
        for wish in self.net.wishes.take() {
            self.asks.push(match wish {
                Wish::Close => Ask::Close,
                Wish::Leave(url) => Ask::Leave(url),
            });
        }
        std::mem::take(&mut self.asks)
    }

    fn ask(&mut self, ask: Ask) {
        if !self.asks.contains(&ask) {
            self.asks.push(ask);
        }
    }

    fn redraw(&mut self) {
        self.dirty = true;
        self.ask(Ask::Redraw);
    }

    /// The address the page has now, which scripts change too.
    pub fn url(&self) -> Option<String> {
        self.doc.as_ref().map(|d| d.inner().base_url().to_string())
    }

    // Loading.

    /// Shows an address. One outside of the app is only told.
    pub fn navigate(&mut self, url: &str) {
        self.go_to(url, None, None);
    }

    fn go_to(&mut self, url: &str, navigation: Option<Navigation>, to: Option<usize>) {
        let Some(url) = inside(url) else {
            self.asks.push(Ask::Leave(url.to_owned()));
            return;
        };
        if navigation.is_none() && !self.script.engine_running() && self.go_to_fragment(&url) {
            return;
        }
        self.loading += 1;
        self.coming = Some(Coming { navigation, to });
        self.asks.push(Ask::Load(self.loading, url));
    }

    /// Scrolls to a part of the page that is there, when that is all `url` asks.
    fn go_to_fragment(&mut self, url: &str) -> bool {
        let Some((page, id)) = url.split_once('#') else {
            return false;
        };
        let now = self.url().unwrap_or_default();
        let Some(doc) = self.doc.as_mut().filter(|_| without_fragment(&now) == page) else {
            return false;
        };
        self.script.fragment(doc, url);
        doc.inner_mut().set_base_url(url);
        let id = id.replace(['\\', '"'], "");
        if let Some(target) = doc.select(&format!("[id=\"{id}\"]")) {
            doc.resolve();
            doc.scroll_into_view(target);
        }
        self.redraw();
        true
    }

    /// What was asked for with [`Ask::Load`] is no document.
    pub fn stays(&mut self, number: u64) {
        if number == self.loading {
            self.coming = None;
        }
    }

    /// The document that was asked for with [`Ask::Load`] is here.
    pub fn arrived(&mut self, number: u64, loaded: Option<Loaded>) {
        // Another one was asked for meanwhile.
        if number != self.loading {
            return;
        }
        let Some(coming) = self.coming.take() else {
            return;
        };
        let Some(loaded) = loaded else {
            eprintln!("krate: a page did not load");
            return;
        };
        mark("document here");
        let path = &loaded.url[krate_doc::ORIGIN.len()..];
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let mut options = krate_doc::Options::new("", path.trim_start_matches('/'));
        options.viewport = self.css_viewport();
        options.scale = self.scale * self.zoom;
        options.scheme = self.scheme;
        options.fonts = self.fonts.clone();
        options.source = Some(Arc::new(self.net.server().clone()));
        options.scrollbars = scrollbars();
        // An error of the app is a page like any other.
        let mut doc = Doc::load(&String::from_utf8_lossy(&loaded.body), &options);
        mark("document parsed");
        doc.inner_mut().set_base_url(&loaded.url);
        if let Some(locale) = krate_native_platform::ui_locale() {
            doc.inner_mut().set_locale(&locale);
        }
        doc.inner_mut().set_smooth_wheel(true);
        self.adopt(doc, coming.navigation.as_ref());
        match coming.to {
            Some(at) => self.at = at,
            None => {
                self.history.truncate(self.at + 1);
                self.history.push(loaded.url);
                self.at = self.history.len() - 1;
            }
        }
        self.asks.push(Ask::Loaded(self.document));
    }

    fn adopt(&mut self, doc: Doc, navigation: Option<&Navigation>) {
        self.leave();
        // A restored view reuses its ViewRef with a fresh Page. A pending
        // trim or accessibility action must still name the old document.
        static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);
        self.document = NEXT_DOCUMENT.fetch_add(1, Ordering::Relaxed);
        self.ticked = false;
        self.composer = Composer::default();
        let doc = self.doc.insert(doc);
        self.since = Instant::now();
        self.script.loaded(doc, navigation);
        mark("scripts opened");
        self.ask(Ask::Cursor(CursorIcon::Default));
        self.redraw();
        self.net.wake();
    }

    /// Ends what the document does.
    pub fn leave(&mut self) {
        // The values belong to the engine, which goes with the document.
        for (value, asked) in std::mem::take(&mut self.queries) {
            drop(value);
            asked.answer(Err("query: the page unloaded before it answered".to_owned()));
        }
        if let Some(doc) = &mut self.doc {
            self.script.unloading(doc);
        }
        self.net.cancel_all();
        self.doc = None;
    }

    /// Back or forward.
    pub fn go(&mut self, by: i32) {
        if self.doc.as_mut().is_some_and(|d| self.script.go(d, by)) {
            self.after_input();
            return;
        }
        if self.script.running() {
            self.run(&format!("history.go({by})"));
            return;
        }
        let to = self.at.checked_add_signed(by as isize);
        if let Some((to, url)) = to.and_then(|to| Some((to, self.history.get(to)?.clone()))) {
            self.go_to(&url, None, Some(to));
        }
    }

    // Scripts.

    pub fn run(&mut self, js: &str) {
        let Some(doc) = &mut self.doc else { return };
        if let Err(e) = self.script.eval_detached(doc, js) {
            eprintln!("krate: a script failed: {e}");
        }
        self.after_input();
    }

    /// Evaluates an expression that makes a string.
    pub fn text_of(&mut self, js: &str, answer: Box<dyn FnOnce(String)>) {
        self.evaluate(js, Asked::Text(answer));
    }

    /// Evaluates an expression, and awaits a promise.
    pub fn query(&mut self, expression: &str, answer: Answer<Queried>) {
        // On a line of its own, so that a comment at its end ends too.
        let js = format!("(async () => await ({expression}\n))()");
        self.evaluate(&js, Asked::Query(answer));
    }

    fn evaluate(&mut self, js: &str, asked: Asked) {
        let started = match &mut self.doc {
            Some(doc) => self.script.start(doc, js),
            None => Err("no page".into()),
        };
        match started {
            Ok(value) => self.queries.push((value, asked)),
            Err(e) => asked.answer(Err(e)),
        }
        self.after_input();
    }

    pub fn drawing(&mut self) {
        self.script.drawing();
    }

    /// What the scripts made to start is mostly garbage then.
    pub fn collect_garbage(&mut self) {
        if let Some(doc) = &mut self.doc {
            self.script.collect_garbage(doc);
            doc.rest();
        }
    }

    pub fn wants_still(&self) -> bool {
        self.script.wants_still()
    }

    /// Nothing new was shown for a moment, so nobody waits for the scripts.
    pub fn still(&mut self) {
        if let Some(doc) = &mut self.doc {
            self.script.still(doc);
        }
    }

    fn answer_queries(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        for (value, asked) in std::mem::take(&mut self.queries) {
            match self.script.value(doc, &value) {
                Some(got) => {
                    drop(value);
                    asked.answer(got);
                }
                None => self.queries.push((value, asked)),
            }
        }
    }

    /// Runs what the scripts have ready. The result is when they have more.
    pub fn tick(&mut self) -> Option<Duration> {
        let doc = self.doc.as_mut()?;
        if !self.script.running() {
            return None;
        }
        let first = !std::mem::replace(&mut self.ticked, true);
        if first {
            mark("scripts start");
        }
        let tick = {
            let _span = logged(Phase::Events);
            // What only time brings, without a picture to bring it.
            if doc.next_animation_event().is_some() {
                doc.set_time(self.since.elapsed().as_secs_f64());
                if doc.next_animation_event() == Some(0.0) {
                    self.script.hear_animations(doc);
                }
            }
            self.script.tick(doc)
        };
        if first {
            mark("scripts ran");
        }
        self.note_changes();
        // The callbacks of an animation run before a frame, which need not
        // change anything.
        if tick.frame {
            self.ask(Ask::Redraw);
        }
        self.answer_queries();
        if let Some(navigation) = tick.navigation {
            let url = navigation.url.clone();
            let to = self.script.take_reload().then_some(self.at);
            self.go_to(&url, Some(navigation), to);
        }
        let animation = self.doc.as_ref().and_then(Doc::next_animation_event);
        let animation = animation.map(|ms| Duration::from_secs_f64(ms.max(1.0) / 1000.0));
        match (tick.again, animation) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether what a task changed is still to be styled.
    pub fn unpictured(&self) -> bool {
        self.script.running() && self.doc.as_ref().is_some_and(Doc::outdated)
    }

    /// Styles without a picture, for a window that gets none: animations and
    /// transitions start and end there too.
    pub fn hear_unseen(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        doc.set_time(self.since.elapsed().as_secs_f64());
        doc.resolve_for_script();
        if doc.next_animation_event().is_some() {
            // The next tick takes them, and says when more come.
            self.script.wake();
        }
    }

    /// The scripts of a new document wait for its first picture. What the user
    /// does before that is for them too: they run first.
    fn hear(&mut self) {
        if !self.ticked {
            self.tick();
        }
    }

    // What the window tells.

    fn css_viewport(&self) -> (u32, u32) {
        let css = |v: u32| ((v as f32 / self.zoom).round() as u32).max(1);
        (css(self.viewport.0), css(self.viewport.1))
    }

    /// A length in pixels of the window as one of the page.
    fn css(&self, v: f32) -> f32 {
        v / self.zoom
    }

    pub fn set_zoom(&mut self, zoom: f64) {
        let zoom = if zoom.is_finite() { zoom } else { 1.0 };
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM) as f32;
        self.lay_out();
    }

    pub fn set_viewport(&mut self, width: u32, height: u32, scale: f32) {
        self.viewport = (width.max(1), height.max(1));
        self.scale = scale;
        self.lay_out();
    }

    fn lay_out(&mut self) {
        let (size, scale) = (self.css_viewport(), self.scale * self.zoom);
        let Some(doc) = &mut self.doc else { return };
        let scaled = (doc.scale() - scale).abs() > 1e-4;
        if scaled {
            doc.set_scale(scale);
        }
        if doc.viewport() != size {
            doc.set_viewport(size.0, size.1);
        } else if !scaled {
            return;
        }
        self.script.environment_changed(doc, true);
        self.redraw();
    }

    /// Hiding or minimizing a window changes every document in it, even
    /// when a new document starts while the window is still hidden.
    pub fn set_visible(&mut self, visible: bool) {
        self.hear();
        self.net.hidden.set(!visible);
        let Some(doc) = &mut self.doc else { return };
        self.script.environment_changed(doc, false);
        self.after_input();
    }

    pub fn set_scheme(&mut self, scheme: Scheme) {
        self.scheme = scheme;
        let Some(doc) = &mut self.doc else { return };
        if doc.scheme() != scheme {
            doc.set_scheme(scheme);
            self.script.environment_changed(doc, false);
            self.redraw();
        }
    }

    /// The settings of the system for motion or contrast changed.
    pub fn preferences_changed(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        doc.refresh_media();
        self.script.environment_changed(doc, false);
        self.redraw();
    }

    /// Whether the window shows through where the page paints nothing.
    pub fn set_clear(&mut self, clear: bool) {
        self.dirty |= self.clear != clear;
        self.clear = clear;
    }

    // Pictures.

    fn animate(&mut self) {
        let _span = logged(Phase::Script);
        let Some(doc) = &mut self.doc else { return };
        let animating = doc.animating();
        if self.script.running() || animating {
            doc.set_time(self.since.elapsed().as_secs_f64());
        }
        if self.script.running() {
            self.script.hear_animations(doc);
            self.script.frame(doc);
        }
        self.dirty |= animating;
    }

    /// Whether the document looks other than the last frame of it.
    fn outdated(&mut self) -> bool {
        self.take_effects();
        let doc = self.doc.as_ref();
        self.dirty |= doc.is_some_and(Doc::outdated);
        std::mem::take(&mut self.dirty)
    }

    /// A frame that was skipped would have shown the same.
    fn verify_skipped(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        if krate_doc::verifying() {
            doc.resolve();
            let now = doc.record().fingerprint();
            assert_eq!(
                self.shown, now,
                "KRATE_DOC_VERIFY_RESOLVE: a frame was skipped"
            );
        }
    }

    /// What to draw next, or nothing when what was drawn last still stands.
    pub fn frame(&mut self) -> Option<Frame> {
        self.animate();
        if let Some(doc) = &mut self.doc
            && doc.scroll_on()
        {
            self.redraw();
        }
        self.answer_queries();
        if !self.outdated() {
            self.verify_skipped();
            return None;
        }
        let doc = self.doc.as_mut()?;
        doc.resolve();
        let mut frame = doc.record();
        frame.clear = self.clear;
        let more = doc.animating();
        // A tick says when time brings the next event, or takes what waits.
        if doc.take_animation_schedule_moved() && self.script.running() {
            self.script.wake();
        }
        if krate_doc::verifying() {
            self.shown = frame.fingerprint();
        }
        if more {
            self.ask(Ask::Redraw);
        }
        // The element that came under the pointer is styled by the next one.
        self.take_effects();
        Some(frame)
    }

    /// The pixels as they would be drawn now, of all of the page when it is
    /// `whole`. It needs no window that can be seen.
    pub fn picture(&mut self, whole: bool) -> Option<krate_doc::Image> {
        self.animate();
        let doc = self.doc.as_mut()?;
        doc.resolve();
        Some(if whole {
            doc.render()
        } else {
            doc.render_viewport()
        })
    }

    // Input. Positions are in pixels of the window, from the corner of the view.

    /// Notes what an event or a call did.
    fn after_input(&mut self) {
        if self.composer.active() {
            let mut lost = false;
            self.compose(|composer, doc, tell| lost = composer.check(doc, tell));
            if lost {
                self.ask(Ask::Recompose);
            }
        }
        self.note_changes();
        if self.doc.as_ref().is_some_and(Doc::scrolls_on) {
            // The pointer may be where a box scrolls by itself.
            self.ask(Ask::Redraw);
        }
        // The scripts have work now, and it is not done under the event.
        self.net.wake();
    }

    /// Acts on what the document asked for while it or a script did something.
    fn take_effects(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let effects = doc.take_effects();
        if let Some(formats) = effects.clipboard_formats {
            crate::native::write_formats(formats);
        } else if let Some(text) = effects.clipboard_write {
            crate::native::write_text(&text);
        }
        if effects.clipboard_read {
            doc.paste_formats(crate::native::read_all(), effects.clipboard_plain);
            self.redraw();
            // It may have copied, or asked for more.
            return self.take_effects();
        }
        if effects.drag
            && let Some(out) = doc.drag_out()
        {
            let image = out.image.and_then(|n| doc.picture_of(n));
            let scale = doc.scale();
            let hot = |v: f32| (v * scale).round() as i32;
            self.asks.push(Ask::Drag(Box::new(Dragged {
                formats: out.formats,
                allowed: out.allowed,
                image,
                hot: (hot(out.hot.0), hot(out.hot.1)),
            })));
        }
        if let Some(input) = effects.pick_files {
            let multiple = krate_doc::dom::attribute(doc.inner(), input, "multiple").is_some();
            self.asks.push(Ask::Files(input, multiple));
        }
        if effects.redraw {
            self.redraw();
        }
        if let Some(icon) = effects.cursor {
            self.ask(Ask::Cursor(icon));
        }
        for select in effects.select_changed {
            self.select_changed(select);
        }
        if let Some(select) = effects.select_popup {
            self.ask(Ask::Select(select));
        }
        if let Some(input) = effects.date_popup {
            self.ask(Ask::Date(input));
        }
        if let Some((target, x, y)) = effects.context_menu {
            self.ask(Ask::Context(target, x, y));
        }
        if let Some(url) = effects.navigate.into_iter().next() {
            self.navigate(&url);
        }
    }

    /// The same, after which the document may look other than it is shown.
    fn note_changes(&mut self) {
        self.take_effects();
        if self.doc.as_ref().is_some_and(Doc::outdated) {
            self.redraw();
        }
    }

    pub fn pointer_move(&mut self, x: f32, y: f32, mods: u32) {
        let (x, y) = (self.css(x), self.css(y));
        if let Some(doc) = &mut self.doc {
            doc.pointer_move(x, y, mods);
        }
        self.after_input();
    }

    pub fn pointer_down(&mut self, x: f32, y: f32, button: Button, mods: u32) {
        self.hear();
        self.finish_composing();
        let (x, y) = (self.css(x), self.css(y));
        if let Some(doc) = &mut self.doc {
            doc.pointer_down(x, y, button, mods);
        }
        self.after_input();
    }

    pub fn contact(&mut self, x: f32, y: f32, contact: Contact, mods: u32) {
        self.hear();
        if contact.phase == ContactPhase::Down {
            self.finish_composing();
        }
        let (x, y) = (self.css(x), self.css(y));
        if let Some(doc) = &mut self.doc {
            doc.contact(x, y, &contact, mods);
        }
        self.after_input();
    }

    pub fn long_press(&mut self, contact: Contact) {
        if let Some(doc) = &mut self.doc {
            doc.long_press(&contact);
        }
        self.after_input();
    }

    pub fn pointer_up(&mut self, x: f32, y: f32, button: Button, mods: u32) {
        let (x, y) = (self.css(x), self.css(y));
        if let Some(doc) = &mut self.doc {
            let dragging = doc.dragging();
            doc.pointer_up(x, y, button, mods);
            if dragging && !doc.dragging() {
                self.asks.push(Ask::DragOver);
            }
        }
        self.after_input();
    }

    // Dragging. What comes over the page may be its own.

    pub fn drag_over(
        &mut self,
        x: f32,
        y: f32,
        mods: u32,
        types: &[String],
        allowed: Allowed,
    ) -> Effect {
        let (x, y) = (self.css(x), self.css(y));
        let Some(doc) = &mut self.doc else {
            return Effect::None;
        };
        if !doc.dragging() {
            doc.drag_enter(types, allowed);
        }
        let effect = doc.drag_over(x, y, mods);
        self.after_input();
        effect
    }

    pub fn drag_leave(&mut self) {
        if let Some(doc) = &mut self.doc {
            doc.drag_leave();
        }
        self.after_input();
    }

    pub fn drag_drop(&mut self, x: f32, y: f32, mods: u32, data: Vec<Format>) -> Effect {
        let (x, y) = (self.css(x), self.css(y));
        let Some(doc) = &mut self.doc else {
            return Effect::None;
        };
        if !doc.dragging() {
            let types: Vec<String> = data.iter().map(|f| f.name.clone()).collect();
            doc.drag_enter(&types, Allowed::default());
            doc.drag_over(x, y, mods);
        }
        let own = doc.drags_own();
        let effect = doc.drag_drop(x, y, mods, (!own).then_some(data));
        self.after_input();
        effect
    }

    /// What was dragged from here has been dropped in another program, or nowhere.
    pub fn drag_done(&mut self, effect: Effect) {
        if let Some(doc) = &mut self.doc {
            doc.drag_end(effect);
        }
        self.after_input();
    }

    pub fn secret_focus(&mut self) -> bool {
        self.doc.as_ref().is_some_and(krate_doc::Doc::focus_is_secret)
    }

    pub fn title_tip(&mut self) -> Option<String> {
        self.doc.as_ref()?.title_at_hover()
    }

    pub fn pointer_leave(&mut self) {
        if let Some(doc) = &mut self.doc
            && !doc.dragging()
        {
            doc.pointer_leave();
        }
        self.after_input();
    }

    /// The system took the pointer: the release of the button never comes.
    pub fn pointer_cancel(&mut self) {
        if let Some(doc) = &mut self.doc {
            doc.pointer_cancel();
        }
        self.after_input();
    }

    pub fn wheel(&mut self, at: (f32, f32), by: (f64, f64), lines: bool, mods: u32) {
        let (x, y) = (self.css(at.0), self.css(at.1));
        let (width, height) = self.css_viewport();
        let by = if lines {
            (by.0 * wheel_step(width), by.1 * wheel_step(height))
        } else {
            (by.0 / f64::from(self.zoom), by.1 / f64::from(self.zoom))
        };
        if let Some(doc) = &mut self.doc {
            doc.wheel(x, y, by.0, by.1, false, !lines, mods);
        }
        self.after_input();
    }

    pub fn swipe(&mut self, at: (f32, f32), mut swipe: Swipe, mods: u32) {
        let (x, y) = (self.css(at.0), self.css(at.1));
        swipe.dx /= f64::from(self.zoom);
        swipe.dy /= f64::from(self.zoom);
        if let Some(doc) = &mut self.doc {
            doc.swipe(x, y, &swipe, mods);
        }
        self.after_input();
    }

    pub fn pinch(&mut self, at: (f32, f32), by: f64, mods: u32) {
        let (x, y) = (self.css(at.0), self.css(at.1));
        if let Some(doc) = &mut self.doc {
            doc.pinch(x, y, by, mods);
        }
        self.after_input();
    }

    pub fn key_down(&mut self, key: &str, mods: u32, repeat: bool) {
        self.key_press(&KeyPress {
            key: key.to_owned(),
            mods,
            repeat,
            ..KeyPress::default()
        });
    }

    /// A key of a system whose key bindings come with it.
    pub fn key_press(&mut self, press: &KeyPress) {
        // On a Mac they move by words.
        let key = press.key.as_str();
        if cfg!(not(target_os = "macos"))
            && press.mods == MOD_ALT
            && matches!(key, "ArrowLeft" | "ArrowRight")
        {
            self.go(if key == "ArrowLeft" { -1 } else { 1 });
            return;
        }
        self.hear();
        let Some(doc) = &mut self.doc else { return };
        if doc.dragging() && press.key == "Escape" {
            self.asks.push(Ask::DragOver);
        }
        if !doc.key_press(press) {
            if !doc.focus_takes_text() {
                for command in press.commands.iter().flatten() {
                    self.scroll_command(command);
                }
            }
            self.default_key(&press.key, press.mods);
        }
        self.after_input();
    }

    /// Shows a key to the page alone. True when that took it.
    pub fn key_heard(&mut self, press: &KeyPress) -> bool {
        let taken = self.doc.as_mut().is_some_and(|doc| doc.key_heard(press));
        self.after_input();
        taken
    }

    pub fn key_release(&mut self, press: &KeyPress) {
        if let Some(doc) = &mut self.doc {
            doc.key_release(press);
        }
        self.after_input();
    }

    /// Does what the system says a key is for: in the text field with the
    /// keyboard, or else with the page.
    pub fn key_commands(&mut self, commands: &[String]) {
        for command in commands {
            let Some(doc) = &mut self.doc else { return };
            if doc.focus_takes_text() {
                doc.key_command(command);
            } else {
                self.scroll_command(command);
            }
        }
        self.after_input();
    }

    fn scroll_command(&mut self, command: &str) {
        let Some(doc) = &mut self.doc else { return };
        let (x, y) = doc.viewport_scroll();
        let screen = (f64::from(doc.viewport().1) - OVERLAP).max(OVERLAP);
        let to = match command {
            "moveToBeginningOfDocument:" => 0.0,
            "moveToEndOfDocument:" => f64::from(doc.page_size().1),
            // What Option and an arrow do.
            "moveToBeginningOfParagraph:" => y - screen,
            "moveToEndOfParagraph:" => y + screen,
            // The key itself does the rest.
            _ => return,
        };
        doc.scroll_viewport_to(x, to);
        doc.request_redraw();
    }

    fn default_key(&mut self, key: &str, mods: u32) {
        if mods & !MOD_SHIFT == MOD_CTRL {
            match key {
                "+" | "=" => self.ask(Ask::Zoom(ZoomKey::In)),
                "-" | "_" => self.ask(Ask::Zoom(ZoomKey::Out)),
                "0" => self.ask(Ask::Zoom(ZoomKey::Reset)),
                _ => {}
            }
        }
        let Some(doc) = &mut self.doc else { return };
        if doc.focus_takes_text() || mods & (MOD_CTRL | MOD_ALT | MOD_META) != 0 {
            return;
        }
        let (_, height) = doc.viewport();
        let (x, y) = doc.viewport_scroll();
        let screen = (f64::from(height) - OVERLAP).max(OVERLAP);
        let to = match key {
            "ArrowDown" => y + LINE,
            "ArrowUp" => y - LINE,
            "PageDown" => y + screen,
            "PageUp" => y - screen,
            " " if mods & MOD_SHIFT != 0 => y - screen,
            " " if doc.focused().is_none() => y + screen,
            "Home" => 0.0,
            "End" => f64::from(doc.page_size().1),
            _ => return,
        };
        doc.scroll_viewport_to(x, to);
        doc.request_redraw();
    }

    pub fn key_up(&mut self, key: &str, mods: u32) {
        if let Some(doc) = &mut self.doc {
            doc.key_up(key, mods);
        }
        self.after_input();
    }

    // Selects and editing.

    /// The user changed the choice: `input` and `change` are due.
    fn select_changed(&mut self, select: NodeId) {
        let Some(doc) = &mut self.doc else { return };
        doc.emit_select_events(select);
        // Compiled pages heard the listeners above.
        if self.script.engine_running() {
            let number = select.as_u64();
            let js = format!("globalThis[Symbol.for('krate.user')]?.selectChanged({number})");
            if let Err(e) = self.script.eval_detached(doc, &js) {
                eprintln!("krate: the events of a select: {e}");
            }
        }
        self.redraw();
    }

    /// What the dialog of a file input answered.
    pub fn choose_files(&mut self, input: NodeId, paths: Vec<std::path::PathBuf>) {
        let Some(doc) = &mut self.doc else { return };
        if doc.contains(input) {
            doc.choose_files(input, paths);
        }
        self.after_input();
    }

    pub fn choose_option(&mut self, select: NodeId, index: usize) {
        let Some(doc) = &mut self.doc else { return };
        if doc.contains(select) {
            doc.select_choose(select, index);
        }
        self.after_input();
    }

    /// The value the user chose in the picker of a date field.
    pub fn choose_date(&mut self, input: NodeId, value: &str) {
        let Some(doc) = &mut self.doc else { return };
        doc.choose_date(input, value);
        self.after_input();
    }

    /// There is no inspector and no spelling checker.
    pub fn can_do(command: &PageCommand) -> Result<()> {
        let missing = match command {
            PageCommand::Inspect => "the inspector",
            PageCommand::Learn => "the spelling checker",
            _ => return Ok(()),
        };
        Err(Error::Unsupported(missing.into()))
    }

    pub fn command(&mut self, command: &PageCommand) {
        let (what, text) = match command {
            PageCommand::Undo => (EditCommand::Undo, ""),
            PageCommand::Redo => (EditCommand::Redo, ""),
            PageCommand::Cut => (EditCommand::Cut, ""),
            PageCommand::Copy => (EditCommand::Copy, ""),
            PageCommand::Paste => (EditCommand::Paste, ""),
            PageCommand::SelectAll => (EditCommand::SelectAll, ""),
            PageCommand::Delete => (EditCommand::Delete, ""),
            PageCommand::Replace(text) => (EditCommand::InsertText, &**text),
            _ => return,
        };
        if let Some(doc) = &mut self.doc {
            doc.edit_command(what, text);
        }
        self.after_input();
    }

    // Input methods.

    /// Where the caret is for an input method, in pixels of the window from the
    /// corner of the view.
    pub fn caret(&mut self) -> Option<[f32; 4]> {
        let at = self.doc.as_mut()?.caret()?;
        Some(at.map(|v| v * self.zoom))
    }

    /// The text about the caret. `None` while it is being composed: an input
    /// method keeps what it was told before.
    pub fn text_around(&mut self) -> Option<Option<krate_doc::Around>> {
        if self.composer.active() {
            return None;
        }
        Some(self.doc.as_mut()?.text_around())
    }

    pub fn ime(&mut self, ime: &Ime) {
        self.compose(|composer, doc, tell| composer.ime(doc, ime, tell));
        self.after_input();
    }

    /// Ends what is composed, as a click does.
    fn finish_composing(&mut self) {
        if self.composer.active() {
            self.compose(Composer::finish);
            self.ask(Ask::Recompose);
        }
    }

    fn compose(&mut self, what: impl FnOnce(&mut Composer, &mut Doc, Tell<'_>)) {
        let Some(doc) = &mut self.doc else { return };
        let script = &mut self.script;
        let mut tell = |doc: &mut Doc, field: NodeId, event: &'static str, data: &str| {
            let stops = doc.tell_composition(field, event, data);
            // Compiled pages heard it as listeners, just now.
            if !script.engine_running() {
                return stops;
            }
            let data = serde_json::Value::from(data);
            let js = format!(
                "globalThis[Symbol.for('krate.user')]?.compose({}, '{event}', {data})",
                field.as_u64()
            );
            // Only this one can keep the text out.
            let told = if event == "beforeinput" {
                script.eval(doc, &js).map(|answer| answer == "1")
            } else {
                script.eval_detached(doc, &js).map(|()| false)
            };
            match told {
                Ok(prevented) => stops || prevented,
                Err(e) => {
                    eprintln!("krate: the events of an input method: {e}");
                    stops
                }
            }
        };
        what(&mut self.composer, doc, &mut tell);
    }

    // Assistive technologies.

    /// The number of the document that is shown.
    pub fn document(&self) -> u64 {
        self.document
    }

    /// Does what a screen reader asks for something in the document.
    pub fn act(&mut self, target: &Target, action: &Action) {
        self.hear();
        if let Some(doc) = &mut self.doc {
            doc.act(target, action);
        }
        self.after_input();
    }

    // Search.

    pub fn find(&mut self, text: &str, options: krate_doc::FindOptions) -> u32 {
        let Some(doc) = &mut self.doc else { return 0 };
        let found = doc.find(text, options);
        self.redraw();
        found.matches
    }

    pub fn stop_find(&mut self) {
        if let Some(doc) = &mut self.doc {
            doc.stop_find();
        }
        self.redraw();
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.leave();
    }
}

#[cfg(test)]
fn test_page(runtime: &tokio::runtime::Runtime) -> Page {
    use crate::net::Server;
    use crate::script::LocalStore;
    use krate_native_platform::{Handler, Request, ResponseFuture, ViewRef};

    struct NoRequests;

    impl Handler for NoRequests {
        fn handle(self: Arc<Self>, _: Request) -> ResponseFuture {
            unreachable!("the document is supplied directly")
        }
    }

    let server = Server {
        view: ViewRef(1),
        handler: Arc::new(NoRequests),
        runtime: runtime.handle().clone(),
    };
    let net = Rc::new(PageNet::new(server, Arc::new(|| {}), false));
    let scripts = Scripts::new(None, net.clone(), Rc::new(LocalStore::new(None)));
    Page::new(net, scripts, Scheme::Light, 1.0)
}

#[test]
fn a_restored_view_cannot_match_a_pending_trim() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let restore = || test_page(&runtime);
    let load = |page: &mut Page| {
        page.adopt(
            Doc::load("<p>one</p>", &krate_doc::Options::new("", "index.html")),
            None,
        );
        page.document()
    };
    let pending = load(&mut restore());
    let mut restored = restore();
    let current = load(&mut restored);
    assert_ne!(pending, current);
    assert_ne!(current, load(&mut restored));
}

#[cfg(feature = "script")]
#[test]
fn a_busy_page_does_not_collect_on_its_way_out_of_a_dialog() {
    use crate::native::rest_views;
    use crate::view::View;
    use krate_native_platform::{ViewRef, WindowRef};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut page = test_page(&runtime);
    page.adopt(
        Doc::load(
            "<main>old</main>",
            &krate_doc::Options::new("", "index.html"),
        ),
        None,
    );
    let view = View::new(ViewRef(1), WindowRef(1), page.net.clone(), page);
    let views = std::slice::from_ref(&view);
    let gone = || {
        view.now(|p| {
            p.script
                .eval(p.doc.as_mut().unwrap(), "previous.deref() === undefined")
                .unwrap()
        })
        .unwrap()
    };

    let detach = "(() => {
        const old = document.querySelector('main');
        old.cycle = old;
        globalThis.previous = new WeakRef(old);
        old.remove();
    })()";
    // A dialog pumps jobs while the script still holds the page.
    let collected = view
        .now(|p| {
            p.run(detach);
            rest_views(views, || {})
        })
        .unwrap();
    view.settle();
    assert_eq!(gone(), "false", "cleanup ran as the dialog returned");
    assert!(!collected);
    assert!(rest_views(views, || {}));
    assert_eq!(gone(), "true");
}
