//! A document for the native renderer: HTML and CSS in, styled boxes and
//! pixels out. Styles come from Stylo, layout from Taffy and Parley, all
//! through the Blitz crates. Scripts are not run here: a script engine
//! (`krate-script`) attaches through `Doc::set_script_hook`.

/// Browser-compatible platform tokens shared by the native script engines.
pub fn navigator_platform() -> &'static str {
    if cfg!(windows) {
        "Win32"
    } else if cfg!(target_os = "macos") {
        "MacIntel"
    } else if cfg!(target_arch = "aarch64") {
        "Linux aarch64"
    } else {
        "Linux x86_64"
    }
}

pub fn user_agent_platform() -> &'static str {
    if cfg!(all(windows, target_arch = "aarch64")) {
        "Windows NT 10.0; ARM64"
    } else if cfg!(all(windows, target_pointer_width = "64")) {
        "Windows NT 10.0; Win64; x64"
    } else if cfg!(windows) {
        "Windows NT 10.0"
    } else if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_arch = "aarch64") {
        "X11; Linux aarch64"
    } else {
        "X11; Linux x86_64"
    }
}

pub mod ax;
mod boxes;
mod caret;
pub mod classify;
pub mod control;
pub mod dom;
mod edit;
pub mod editing;
mod events;
mod filter;
mod find;
mod fonts;
mod glyphs;
pub mod ids;
mod input;
mod markers;
mod net;
pub mod observe;
mod ops;
mod paint;
pub mod picker;
pub mod parse;
pub mod profile;
pub mod select;
mod shell;
pub mod tiles;
pub mod waapi;
pub use blitz_dom::animation_events::{AnimationEventKind, AnimationEventRecord};
mod tip;
mod contact;
pub use caret::Around;
pub use events::related_target;
pub use contact::{pointer_code, Contact, ContactPhase, SLOP};
pub use style::servo::media_features::{preferences, set_preferences};

/// [`preferences`] as scripts have them: 1 less motion, 2 more contrast.
pub fn preference_bits() -> f64 {
    let (motion, contrast) = preferences();
    f64::from(u8::from(motion) + 2 * u8::from(contrast))
}
pub mod toplayer;

pub use blitz_dom::{
    css_property_is_supported, local_name, ns, Attribute, BaseDocument, Node as DomNode, NodeData, NodeId, QualName,
    ScrollBehavior, ScrollLogicalPosition,
};
/// The engine's event data, for listeners that need more than `Payload`.
pub use blitz_traits::events::{DomEvent, DomEventData};
pub use boxes::{json_str, write_json, ElementBox, PROPS};
pub use edit::{EditCommand, EditState};
pub use events::{
    dispatch_synthetic, event_name, window_node, Dispatcher, Event, Hooked, ListenerId, Listeners,
    Change, Payload, Phase, ScriptHook, UserEvent, UserHook, UserKind, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT,
    TOLD,
};
pub use find::{occurrences, FindOptions, Found};
pub use fonts::{FontConfig, Generic};
pub use glyphs::{set_system_text_rendering, text_rendering, Lcd, TextRendering};
pub use input::{dom_click_event, focusable, Button, KeyPress, Swipe, SwipePhase, SwipeSource};
pub use markers::{Marker, MarkerKind, Markers};
pub use net::{DirProvider, NetLog, Source, ORIGIN};
pub use ops::{ClassMode, RangeMode};
pub use paint::Image;
pub use select::{SelectGroup, SelectModel, SelectOption};
pub use shell::{CursorIcon, Effects};

use blitz_dom::{DocumentConfig, RestyleHint, StyleThreading, UserAgentStylesheet};
use blitz_traits::shell::{ColorScheme, Viewport};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Once};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Light,
    Dark,
}

pub use blitz_dom::ScrollbarPlatform;

#[derive(Clone, Debug)]
pub struct Options {
    /// The site root: stylesheets, fonts and images resolve inside it.
    pub root: PathBuf,
    /// The page's path below the root, for example `docs/intro/index.html`.
    /// Relative URLs in the page resolve against it.
    pub page: String,
    /// Viewport size in CSS pixels.
    pub viewport: (u32, u32),
    /// Device pixels per CSS pixel.
    pub scale: f32,
    pub scheme: Scheme,
    pub fonts: FontConfig,
    /// Serves the site instead of the directory `root`; see [`Source`].
    pub source: Option<Arc<dyn Source>>,
    /// The scrollbars of the system.
    pub scrollbars: ScrollbarPlatform,
}

impl std::fmt::Debug for dyn Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Source")
    }
}

impl Options {
    pub fn new(root: impl Into<PathBuf>, page: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            page: page.into(),
            viewport: (1280, 800),
            scale: 1.0,
            scheme: Scheme::Light,
            fonts: FontConfig::default(),
            source: None,
            scrollbars: ScrollbarPlatform::Overlay,
        }
    }
}

/// Milliseconds spent in each phase of the first pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    /// HTML parsing, including reading and parsing the resources it names.
    pub parse_ms: f64,
    pub style_ms: f64,
    pub layout_ms: f64,
}

pub struct Doc {
    doc: BaseDocument,
    net: Arc<DirProvider>,
    fonts: fonts::Resolver,
    scheme: Scheme,
    /// Animation clock in seconds. Advanced by `settle`.
    now: f64,
    timing: Timing,
    /// Viewport in CSS pixels and device pixels per CSS pixel.
    size: (u32, u32),
    scale: f32,
    root: PathBuf,
    page: String,
    shell: Arc<shell::Shell>,
    listeners: Listeners,
    outcome: events::Outcome,
    hook: Option<ScriptHook>,
    user: Option<UserHook>,
    markers: Markers,
    /// Pointer buttons held, as DOM `buttons` bits.
    buttons: u8,
    /// Where the pointer was last seen, in viewport coordinates.
    pointer: Option<(f32, f32)>,
    /// The finger or pen whose event is being handled.
    contact: Option<(blitz_traits::events::BlitzPointerId, blitz_traits::events::PointerDetails, bool)>,
    /// The fingers that are down.
    fingers: Vec<contact::Gesture>,
    finger_drag: bool,
    /// Where the mouse events of the last tap were.
    tapped: Option<(f32, f32)>,
    find: find::FindState,
    /// `NodeTree::moves` when the last frame was recorded.
    drawn: Option<u64>,
    /// What was typed at a closed select, and when the last key came.
    typeahead: (String, Option<Instant>),
}

impl Doc {
    /// Parses `html` as the page `opts.page` of the site in `opts.root`, loads
    /// what it references, resolves styles and lays it out.
    pub fn load(html: &str, opts: &Options) -> Self {
        enable_css_features();
        let net = Arc::new(match &opts.source {
            Some(source) => DirProvider::with_source(source.clone()),
            None => DirProvider::new(&opts.root),
        });
        let (font_ctx, resolver) = fonts::build(&opts.fonts);
        let shell = Arc::new(shell::Shell::default());
        let config = DocumentConfig {
            viewport: Some(viewport(opts.viewport, opts.scale, opts.scheme)),
            shell_provider: Some(shell.clone()),
            navigation_provider: Some(shell.clone()),
            base_url: Some(format!("{ORIGIN}{}", url_path(&opts.page))),
            net_provider: Some(net.clone()),
            font_ctx: Some(font_ctx),
            html_parser_provider: Some(Arc::new(blitz_html::HtmlProvider)),
            // The style threads help with large changes only.
            style_threading: StyleThreading::Parallel,
            ua_stylesheets: user_agent_sheets(),
            ..Default::default()
        };

        let t0 = Instant::now();
        let mut doc = parse::page(html, config, &opts.page);
        if html.contains("shadowrootmode") {
            doc.attach_declarative_shadow_roots();
        }
        // The provider answers inside `fetch`, so every response (and those
        // of nested requests such as fonts named by a stylesheet) is queued
        // by the time the messages are handled.
        while doc.has_pending_critical_resources() {
            let before = net.log().loaded.len();
            doc.handle_messages();
            if net.log().loaded.len() == before {
                break;
            }
        }
        doc.handle_messages();
        let parse_ms = ms(t0);

        doc.set_scrollbar_platform(opts.scrollbars);

        let t1 = Instant::now();
        doc.resolve_stylist(0.0);
        let style_ms = ms(t1);
        let t2 = Instant::now();
        doc.resolve(0.0);
        let layout_ms = ms(t2);

        doc.set_own_selection(true);
        let markers = Markers::build(&doc);
        let mut this = Self {
            doc,
            net,
            fonts: resolver,
            scheme: opts.scheme,
            now: 0.0,
            timing: Timing {
                parse_ms,
                style_ms,
                layout_ms,
            },
            size: opts.viewport,
            scale: opts.scale,
            root: opts.root.clone(),
            page: opts.page.trim_start_matches('/').to_string(),
            shell,
            listeners: Listeners::default(),
            outcome: events::Outcome::default(),
            hook: None,
            user: None,
            markers,
            buttons: 0,
            pointer: None,
            contact: None,
            fingers: Vec::new(),
            finger_drag: false,
            tapped: None,
            find: find::FindState::default(),
            drawn: None,
            typeahead: (String::new(), None),
        };
        // Images and fonts requested during the first pass.
        this.resolve();
        this.shell.take();
        this
    }

    /// Attaches a script engine: `hook` sees every DOM event before its
    /// default action. `None` detaches it.
    pub fn set_script_hook(&mut self, hook: Option<ScriptHook>) {
        self.hook = hook;
    }

    /// The hook that is attached now.
    pub fn script_hook(&self) -> Option<ScriptHook> {
        self.hook.clone()
    }

    /// What a script engine needs to dispatch events on `inner_mut()`.
    pub fn dispatcher(&self) -> Dispatcher {
        Dispatcher {
            listeners: self.listeners.clone(),
            outcome: self.outcome.clone(),
            hook: self.hook.clone(),
            user: self.user.clone(),
        }
    }

    /// The hook [`Self::set_user_hook`] installed, for who replaces it for a while.
    pub fn user_hook(&self) -> Option<UserHook> {
        self.user.clone()
    }

    /// The same for the events of editing, the clipboard and dragging.
    pub fn set_user_hook(&mut self, hook: Option<UserHook>) {
        self.user = hook;
    }

    /// The loader of the site directory.
    pub fn net(&self) -> Arc<DirProvider> {
        self.net.clone()
    }

    /// The animation clock in seconds.
    pub fn time(&self) -> f64 {
        self.now
    }

    /// The window side of the document, for requests a script makes.
    pub fn shell_redraw(&self) {
        self.shell.mark_redraw();
    }

    /// Reads `opts.page` from `opts.root` and loads it.
    pub fn open(opts: &Options) -> std::io::Result<Self> {
        if let Some(source) = &opts.source {
            let url = format!("{ORIGIN}{}", url_path(&opts.page));
            let bytes = source
                .read(&url)
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, url))?;
            return Ok(Self::load(&String::from_utf8_lossy(&bytes), opts));
        }
        let html = std::fs::read_to_string(opts.root.join(opts.page.trim_start_matches('/')))?;
        Ok(Self::load(&html, opts))
    }

    /// Restyles and lays out whatever changed since the last call.
    pub fn resolve(&mut self) {
        let _span = profile::span(profile::Phase::Resolve);
        if self.doc.needs_resolve_at(self.now) {
            profile::count(|c| c.resolves += 1);
        }
        // A response can start further requests (a stylesheet names fonts),
        // so run until nothing new arrives.
        for _ in 0..8 {
            let before = self.net.loaded();
            self.doc.resolve(self.now);
            if self.net.loaded() == before {
                break;
            }
        }
        editing::paint(&mut self.doc);
    }

    /// The same for a script that reads the layout. Most reads follow no change and
    /// cost nothing; what only shows waits for the next `resolve`.
    pub fn resolve_for_script(&mut self) {
        let work = self.doc.needs_resolve_at(self.now);
        profile::count(|c| {
            c.flushes += 1;
            c.resolves += work as u64;
        });
        self.doc.resolve_for_script(self.now);
    }

    /// Nobody does anything with the document for a while: it takes less memory
    /// until then.
    pub fn rest(&mut self) {
        self.doc.pack_texts();
    }

    /// Moves the animation clock far ahead so finite animations and
    /// transitions are at their end state.
    pub fn settle(&mut self) {
        for _ in 0..4 {
            if !self.doc.is_animating() {
                break;
            }
            self.now += 3600.0;
            self.resolve();
        }
    }

    /// Sets the viewport size in CSS pixels.
    pub fn set_viewport(&mut self, width: u32, height: u32) {
        self.size = (width, height);
        self.doc
            .set_viewport(viewport(self.size, self.scale, self.scheme));
    }

    /// Sets the number of device pixels per CSS pixel.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.doc
            .set_viewport(viewport(self.size, self.scale, self.scheme));
    }

    pub fn set_scheme(&mut self, scheme: Scheme) {
        self.scheme = scheme;
        self.doc
            .set_viewport(viewport(self.size, self.scale, scheme));
    }

    /// Evaluates the media queries again, after [`set_preferences`] changed.
    pub fn refresh_media(&mut self) {
        let was = self.doc.media_type().clone();
        // A change of the medium and back is how the engine rebuilds its device.
        self.doc.set_media_type(style::media_queries::MediaType::print());
        self.doc.set_media_type(was);
    }

    /// Viewport size in CSS pixels.
    pub fn viewport(&self) -> (u32, u32) {
        self.size
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// The site root and the page's path below it.
    pub fn location(&self) -> (&std::path::Path, &str) {
        (&self.root, &self.page)
    }

    /// Whether an animation or transition is running, so that the page
    /// changes with time alone.
    pub fn animating(&self) -> bool {
        self.doc.is_animating()
    }

    /// What CSS animations and transitions have to tell since the last time,
    /// up to the animation clock. Styles are brought up to date first when
    /// something animates.
    pub fn take_animation_events(&mut self) -> Vec<AnimationEventRecord> {
        if !self.doc.has_css_animation_state() {
            return Vec::new();
        }
        self.resolve_for_script();
        self.doc.take_animation_events()
    }

    /// The milliseconds to the next of those events that only time brings, 0
    /// when some wait. None while nothing is to come.
    pub fn next_animation_event(&self) -> Option<f64> {
        self.doc.next_animation_event(self.now)
    }

    /// Whether `next_animation_event` may say something else than before.
    pub fn take_animation_schedule_moved(&mut self) -> bool {
        self.doc.take_animation_schedule_moved()
    }

    /// Moves the animation clock to `seconds` since the page was loaded.
    pub fn set_time(&mut self, seconds: f64) {
        self.now = seconds.max(self.now);
        self.doc.set_animation_clock(self.now);
    }

    pub fn timing(&self) -> Timing {
        self.timing
    }

    pub fn net_log(&self) -> NetLog {
        self.net.log()
    }

    /// The underlying document, for queries.
    pub fn inner(&self) -> &BaseDocument {
        &self.doc
    }

    /// The underlying document, for mutations (`inner_mut().mutate()`).
    pub fn inner_mut(&mut self) -> &mut BaseDocument {
        &mut self.doc
    }

    /// The first element matching a CSS selector.
    pub fn select(&self, selector: &str) -> Option<NodeId> {
        self.doc.query_selector(selector).ok().flatten()
    }

    /// Border box of an element in page coordinates: x, y, width, height,
    /// with transforms applied as `getBoundingClientRect` does.
    pub fn rect(&self, node: NodeId) -> Option<[f64; 4]> {
        let scroll = self.doc.viewport_scroll();
        self.doc
            .get_transformed_bounding_rect(node)
            .map(|r| [r.x + scroll.x, r.y + scroll.y, r.width, r.height])
    }

    /// Sets the scroll offset of a scroll container (`scrollTo`); the offset
    /// is clamped to what the content allows. The viewport is scrolled with
    /// the root element. Layout must be up to date.
    pub fn scroll_to(&mut self, node: NodeId, x: f64, y: f64) {
        self.doc
            .scroll_to(node, x, y, blitz_dom::ScrollBehavior::Instant);
    }

    /// The scroll offset of a scroll container (`scrollLeft`, `scrollTop`).
    pub fn scroll_offset(&self, node: NodeId) -> (f64, f64) {
        self.doc
            .get_node(node)
            .map(|n| (n.scroll_offset().x, n.scroll_offset().y))
            .unwrap_or((0.0, 0.0))
    }

    /// `scrollWidth` and `scrollHeight`: the extent of the content.
    pub fn scroll_size(&self, node: NodeId) -> (f32, f32) {
        self.doc
            .get_node(node)
            .map(|n| (n.scroll_width(), n.scroll_height()))
            .unwrap_or((0.0, 0.0))
    }

    /// `clientWidth` and `clientHeight`: the padding box without scrollbars.
    pub fn client_size(&self, node: NodeId) -> (f32, f32) {
        self.doc
            .get_node(node)
            .map(|n| (n.client_width(), n.client_height()))
            .unwrap_or((0.0, 0.0))
    }

    /// The resolved value of a CSS property, as `getComputedStyle` gives it.
    pub fn style(&self, node: NodeId, property: &str) -> String {
        self.doc.resolved_style_value(node, property)
    }

    pub fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
        self.doc
            .mutate()
            .set_attribute(node, attr_name(name), value);
    }

    pub fn remove_attribute(&mut self, node: NodeId, name: &str) {
        self.doc.mutate().clear_attribute(node, attr_name(name));
    }

    /// Replaces the text of a text node.
    pub fn set_text(&mut self, text_node: NodeId, text: &str) {
        self.doc.mutate().set_node_text(text_node, text);
    }

    /// Moves the pointer to a point in page coordinates; the element there
    /// and its ancestors match `:hover`.
    pub fn hover(&mut self, x: f32, y: f32) {
        self.doc.set_hover_to(x, y);
    }

    /// Marks every element for restyling, as a stylesheet change would.
    pub fn restyle_all(&mut self) {
        let root = self.doc.root_element().id;
        if let Some(root) = self.doc.get_node_mut(root) {
            root.set_restyle_hint(RestyleHint::RESTYLE_SELF | RestyleHint::RESTYLE_DESCENDANTS);
        }
    }

    /// Size of the whole page in CSS pixels: the root's scrollable overflow,
    /// at least the viewport.
    pub fn page_size(&self) -> (u32, u32) {
        let root = self.doc.root_element();
        let (vw, vh) = self.size;
        (
            (root.scroll_width().ceil() as u32).max(vw),
            (root.scroll_height().ceil() as u32).max(vh),
        )
    }

    /// Every element in document order.
    pub fn boxes(&mut self) -> Vec<ElementBox> {
        boxes::collect(&self.doc, &mut self.fonts)
    }

    /// Paints the whole page on the CPU, in device pixels. Meant for a
    /// document whose viewport is not scrolled.
    pub fn render(&mut self) -> Image {
        let (w, h) = self.page_size();
        let s = self.scale as f64;
        paint::render(
            &mut self.doc,
            (w as f64 * s).round() as u32,
            (h as f64 * s).round() as u32,
            s,
        )
    }

    /// Paints what the viewport shows at the current scroll offset. The
    /// window's tiles must add up to exactly this.
    pub fn render_viewport(&mut self) -> Image {
        let s = self.scale as f64;
        paint::render(
            &mut self.doc,
            (self.size.0 as f64 * s).round() as u32,
            (self.size.1 as f64 * s).round() as u32,
            s,
        )
    }

    /// What is seen of an element now, as something that goes with the pointer: a little
    /// transparent, and no larger than it is useful.
    pub fn picture_of(&mut self, node: NodeId) -> Option<Image> {
        const MOST: u32 = 400;
        let r = self.doc.get_client_bounding_rect(node)?;
        let whole = self.render_viewport();
        let s = f64::from(self.scale);
        let at = |v: f64, most: u32| (v * s).round().clamp(0.0, f64::from(most)) as u32;
        let (x0, x1) = (at(r.x, whole.width), at(r.x + r.width, whole.width));
        let (y0, y1) = (at(r.y, whole.height), at(r.y + r.height, whole.height));
        let (width, height) = ((x1 - x0).min(MOST), (y1 - y0).min(MOST));
        if width == 0 || height == 0 {
            return None;
        }
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in y0..y0 + height {
            let from = ((y * whole.width + x0) * 4) as usize;
            for pixel in whole.rgba[from..from + (width * 4) as usize].chunks_exact(4) {
                rgba.extend([pixel[0], pixel[1], pixel[2], (u16::from(pixel[3]) * 7 / 10) as u8]);
            }
        }
        Some(Image {
            width,
            height,
            rgba,
            truncated: false,
        })
    }

    /// The viewport in one raster, without tiles; for tests of the tiles.
    pub fn render_viewport_whole(&mut self) -> Image {
        let s = self.scale as f64;
        paint::render_whole(
            &mut self.doc,
            (self.size.0 as f64 * s).round() as u32,
            (self.size.1 as f64 * s).round() as u32,
            s,
        )
    }

    /// Records the drawing commands for the viewport (see `tiles`).
    pub fn record(&mut self) -> tiles::Frame {
        let s = self.scale as f64;
        let frame = tiles::Frame::record(
            &mut self.doc,
            (self.size.0 as f64 * s).round() as u32,
            (self.size.1 as f64 * s).round() as u32,
            s,
        );
        self.drawn = Some(self.doc.tree().moves());
        frame
    }

    /// Whether the document is not as the last recorded frame shows it: there
    /// is something to style or lay out, or a box or a scroll offset moved.
    /// Changes of nothing else ask for a redraw (`Effects::redraw`).
    pub fn outdated(&self) -> bool {
        self.doc.needs_resolve_at(self.now)
            || self.drawn != Some(self.doc.tree().moves())
    }
}

/// Whether work that is skipped is done all the same, to see that it changes
/// nothing (`KRATE_DOC_VERIFY_RESOLVE`).
pub fn verifying() -> bool {
    blitz_dom::verifying()
}

/// Turns on the CSS features Stylo implements but leaves off by default and
/// Blitz does not turn on. The switches are process-wide.
/// Does on any thread what the first document needs and later ones share: the
/// fonts of the system and the style sheets of the engine. A program calls it
/// while it still opens its window.
pub fn prepare() {
    enable_css_features();
    user_agent_sheets();
    fonts::installed();
}

fn user_agent_sheets() -> Vec<UserAgentStylesheet> {
    static OWN: LazyLock<UserAgentStylesheet> =
        LazyLock::new(|| UserAgentStylesheet::parse(include_str!("ua.css")));
    vec![UserAgentStylesheet::default_sheet(), OWN.clone()]
}

fn enable_css_features() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        use stylo_static_prefs::set_pref;
        // For measuring what the switches change.
        if std::env::var_os("KRATE_DOC_STOCK_PREFS").is_some() {
            return;
        }
        set_pref!("layout.css.text-wrap-style.balance.enabled", true);
        set_pref!("layout.css.text-wrap-style.pretty.enabled", true);
        set_pref!("layout.css.has-selector.enabled", true);
        set_pref!("layout.css.nth-child-of.enabled", true);
        set_pref!("layout.css.container-queries.enabled", true);
        set_pref!("layout.css.at-scope.enabled", true);
        set_pref!("layout.css.starting-style-at-rules.enabled", true);
    });
}

fn viewport(size: (u32, u32), scale: f32, scheme: Scheme) -> Viewport {
    let scheme = match scheme {
        Scheme::Light => ColorScheme::Light,
        Scheme::Dark => ColorScheme::Dark,
    };
    // The engine takes the window in device pixels.
    Viewport::new(
        (size.0 as f32 * scale).round() as u32,
        (size.1 as f32 * scale).round() as u32,
        scale,
        scheme,
    )
}

/// The URL path a file of the site is served at: `a/index.html` is `/a/`.
fn url_path(page: &str) -> String {
    let p = format!("/{}", page.trim_start_matches('/'));
    match p.strip_suffix("index.html") {
        Some(dir) if dir.ends_with('/') => dir.to_string(),
        _ => p,
    }
}

/// The page a link of the site leads to, as a path below the site root:
/// `/about/` is `about/index.html`. `None` for a URL outside the site. The
/// fragment and the query are dropped.
pub fn page_of_url(url: &str) -> Option<String> {
    let path = url.strip_prefix(ORIGIN)?;
    if !path.starts_with('/') {
        return None;
    }
    let path = path.split(['#', '?']).next().unwrap_or("");
    let path = path.trim_start_matches('/');
    Some(if path.is_empty() || path.ends_with('/') {
        format!("{path}index.html")
    } else {
        path.to_string()
    })
}

/// The file of the site a link leads to, tried the way a static server
/// does: the path itself, the directory's `index.html`, the path with
/// `.html`.
pub fn resolve_page(root: &std::path::Path, url: &str) -> Option<String> {
    let page = page_of_url(url)?;
    if page.split('/').any(|part| part == "..") {
        return None;
    }
    let candidates = [
        page.clone(),
        format!("{page}/index.html"),
        format!("{page}.html"),
    ];
    candidates
        .into_iter()
        .find(|candidate| root.join(candidate).is_file())
}

fn attr_name(name: &str) -> QualName {
    QualName::new(None, ns!(), name.into())
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_paths() {
        assert_eq!(url_path("index.html"), "/");
        assert_eq!(url_path("docs/a/index.html"), "/docs/a/");
        assert_eq!(url_path("/404.html"), "/404.html");
        assert_eq!(url_path("xindex.html"), "/xindex.html");
        assert_eq!(
            page_of_url("https://app.localhost/a/?q=1#top").as_deref(),
            Some("a/index.html")
        );
        assert_eq!(
            page_of_url("https://app.localhost/about").as_deref(),
            Some("about")
        );
        assert_eq!(page_of_url("https://example.com/"), None);
    }
}
