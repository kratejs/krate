//! A tray icon as a `StatusNotifierItem` with a menu of `com.canonical.dbusmenu`
//! on the session bus, which every current desktop takes, if with an
//! extension. Where nobody does, the icon goes into the older XEmbed tray; see
//! [`super::status_icon`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, Value};
use zbus::{Connection, fdo};

use super::{bus, status_icon};
use crate::image::Image;
use crate::menu::{ItemKind, MenuItem, label};
use crate::notify::Sender;
use crate::tray::{OnTray, TrayEvent, TrayEventKind, TrayIcon, on_main};
use crate::{AppHandle, Error, Result};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
/// Larger images are not sent.
const MAX_EDGE: u32 = 256;

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher",
    gen_blocking = false
)]
trait Watcher {
    fn register_status_notifier_item(&self, service: &str) -> zbus::Result<()>;
}

/// Width, height and ARGB in network order.
type Pixmap = (i32, i32, Vec<u8>);
type Properties = HashMap<&'static str, Value<'static>>;
/// The number of an item, its properties and its children, which are nodes
/// too.
type Node = (i32, Properties, Vec<Value<'static>>);

/// What the host asks about.
struct Shown {
    app: Sender,
    on_event: OnTray,
    now: Mutex<State>,
}

#[derive(Default)]
struct State {
    icon: TrayIcon,
    pixmaps: Vec<Pixmap>,
    revision: u32,
}

impl Shown {
    fn now(&self) -> MutexGuard<'_, State> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, icon: TrayIcon) -> u32 {
        // An image nobody can read leaves the place empty.
        let image = Image::decode(&icon.png, MAX_EDGE).ok();
        let mut now = self.now();
        now.pixmaps = image.iter().map(pixmap).collect();
        now.icon = icon;
        now.revision += 1;
        now.revision
    }

    fn tell(&self, event: impl Into<TrayEvent>) {
        (self.on_event)(event.into());
    }
}

fn pixmap(image: &Image) -> Pixmap {
    let argb = image.pixels().flat_map(|[r, g, b, a]| [a, r, g, b]);
    // The sides are at most MAX_EDGE.
    (image.width as i32, image.height as i32, argb.collect())
}

struct Item(Arc<Shown>);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    fn activate(&self, _x: i32, _y: i32) {
        self.0.tell(TrayEventKind::Click);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.0.tell(TrayEventKind::MiddleClick);
    }

    /// The panels of Ubuntu call this one instead.
    #[zbus(name = "XAyatanaSecondaryActivate")]
    fn ayatana_secondary_activate(&self, _time: u32) {
        self.0.tell(TrayEventKind::MiddleClick);
    }

    fn context_menu(&self, _x: i32, _y: i32) {
        self.0.tell(TrayEventKind::RightClick);
    }

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        &self.0.app.id
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.0.now().icon.labels().0.into()
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        self.0.now().pixmaps.clone()
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    /// An icon, its image, a title and a text.
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let tip = self.0.now().icon.labels().1.to_owned();
        (String::new(), Vec::new(), tip, String::new())
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU)
    }

    #[zbus(signal)]
    async fn new_icon(at: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(at: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_title(at: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The keys of an item as names, such as `Control` and `S`.
fn shortcut(accelerator: &str) -> Vec<Vec<String>> {
    let name = |key: &str| match key.to_ascii_lowercase().as_str() {
        "cmdorctrl" | "ctrl" | "control" | "cmd" | "command" => "Control".into(),
        "shift" => "Shift".into(),
        "alt" | "option" => "Alt".into(),
        "super" | "meta" | "win" => "Super".into(),
        _ => key.to_owned(),
    };
    vec![accelerator.split('+').map(name).collect()]
}

fn properties(item: &MenuItem) -> Properties {
    let mut out: Properties = HashMap::from([
        ("enabled", (!item.disabled).into()),
        ("visible", true.into()),
    ]);
    if item.kind == ItemKind::Separator {
        out.insert("type", "separator".into());
        return out;
    }
    out.insert("label", label(&item.label, Some(('_', "__"))).into());
    let toggle = match item.kind {
        ItemKind::Check => Some("checkmark"),
        ItemKind::Radio => Some("radio"),
        _ => None,
    };
    if let Some(toggle) = toggle {
        out.insert("toggle-type", toggle.into());
        out.insert("toggle-state", i32::from(item.checked).into());
    }
    if !item.accelerator.is_empty() {
        out.insert("shortcut", shortcut(&item.accelerator).into());
    }
    if item.is_submenu() {
        out.insert("children-display", "submenu".into());
    }
    out
}

/// Every item with its number: 1 and up, in the order of the tree. The menu
/// itself is 0.
fn numbered(items: &[MenuItem]) -> Vec<&MenuItem> {
    fn add<'a>(items: &'a [MenuItem], all: &mut Vec<&'a MenuItem>) {
        for item in items {
            all.push(item);
            if item.is_submenu() {
                add(&item.submenu, all);
            }
        }
    }
    let mut all = Vec::new();
    add(items, &mut all);
    all
}

/// The item with a number.
fn find(items: &[MenuItem], number: i32) -> Option<&MenuItem> {
    let index = usize::try_from(number).ok()?.checked_sub(1)?;
    numbered(items).get(index).copied()
}

/// The items below one, whose number is `number`.
fn children(items: &[MenuItem], number: i32) -> Vec<Value<'static>> {
    let mut next = number;
    let node = |item: &MenuItem| {
        next += 1;
        let number = next;
        let below = if item.is_submenu() {
            next += numbered(&item.submenu).len() as i32;
            children(&item.submenu, number)
        } else {
            Vec::new()
        };
        Value::from((number, properties(item), below))
    };
    items.iter().map(node).collect()
}

fn node(items: &[MenuItem], number: i32) -> Option<Node> {
    if number == 0 {
        let all = HashMap::from([("children-display", "submenu".into())]);
        return Some((0, all, children(items, 0)));
    }
    let item = find(items, number)?;
    let below: &[MenuItem] = if item.is_submenu() {
        &item.submenu
    } else {
        &[]
    };
    Some((number, properties(item), children(below, number)))
}

struct Menu(Arc<Shown>);

impl Menu {
    fn heard(&self, number: i32, event: &str) {
        if event != "clicked" {
            return;
        }
        let id = {
            let now = self.0.now();
            find(&now.icon.menu, number)
                .filter(|i| !i.is_submenu())
                .map(|i| i.id.clone())
        };
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            self.0.tell(TrayEvent::menu(id));
        }
    }
}

fn unknown() -> fdo::Error {
    fdo::Error::InvalidArgs("no such menu item or property".into())
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    /// More levels and properties than the host asked for do no harm.
    fn get_layout(
        &self,
        parent: i32,
        _depth: i32,
        _names: Vec<String>,
    ) -> fdo::Result<(u32, Node)> {
        let now = self.0.now();
        let node = node(&now.icon.menu, parent).ok_or_else(unknown)?;
        Ok((now.revision, node))
    }

    /// No numbers ask for all of them.
    fn get_group_properties(
        &self,
        numbers: Vec<i32>,
        _names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        let now = self.0.now();
        let all = (1..).zip(numbered(&now.icon.menu));
        all.filter(|(n, _)| numbers.is_empty() || numbers.contains(n))
            .map(|(n, item)| (n, properties(item)))
            .collect()
    }

    fn get_property(&self, number: i32, name: &str) -> fdo::Result<Value<'static>> {
        let now = self.0.now();
        let item = find(&now.icon.menu, number).ok_or_else(unknown)?;
        properties(item).remove(name).ok_or_else(unknown)
    }

    fn event(&self, number: i32, event: &str, _data: Value<'_>, _time: u32) {
        self.heard(number, event);
    }

    fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
        for (number, event, ..) in &events {
            self.heard(*number, event);
        }
        Vec::new()
    }

    fn about_to_show(&self, _number: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _numbers: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(signal)]
    async fn layout_updated(at: &SignalEmitter<'_>, revision: u32, parent: i32)
    -> zbus::Result<()>;
}

/// The icon on the bus. It has a connection of its own, so that everything
/// goes away with it.
struct OnBus {
    bus: Connection,
    shown: Arc<Shown>,
}

fn failed(e: zbus::Error) -> Error {
    Error::failed(format!("the system tray: {e}"))
}

/// In a Flatpak the process id is that of the sandbox, and an app owns only
/// names below its id. A watcher takes any name.
fn item_name(flatpak: Option<String>) -> String {
    match flatpak.filter(|id| !id.is_empty()) {
        Some(id) => format!("{id}.StatusNotifierItem"),
        None => format!("org.kde.StatusNotifierItem-{}-1", std::process::id()),
    }
}

impl OnBus {
    /// `None` when no desktop takes such an icon.
    async fn show(bus: Connection, shown: Arc<Shown>) -> Result<Option<Self>> {
        let name = item_name(std::env::var("FLATPAK_ID").ok());
        let serve = async {
            let objects = bus.object_server();
            objects.at(ITEM, Item(shown.clone())).await?;
            objects.at(MENU, Menu(shown.clone())).await?;
            bus.request_name(&*name).await?;
            let watcher = WatcherProxy::new(&bus).await?;
            watcher.register_status_notifier_item(&name).await
        };
        match serve.await {
            Ok(()) => Ok(Some(Self { bus, shown })),
            Err(e) => {
                let nobody = bus::nobody(&e);
                let _ = bus.close().await;
                if nobody { Ok(None) } else { Err(failed(e)) }
            }
        }
    }

    async fn change(&self, icon: TrayIcon) -> Result<()> {
        let revision = self.shown.change(icon);
        let tell = async {
            let item = SignalEmitter::new(&self.bus, ITEM)?;
            Item::new_icon(&item).await?;
            Item::new_tool_tip(&item).await?;
            Item::new_title(&item).await?;
            let menu = SignalEmitter::new(&self.bus, MENU)?;
            Menu::layout_updated(&menu, revision, 0).await
        };
        tell.await.map_err(failed)
    }
}

/// Where the icon is.
#[derive(Default)]
enum Place {
    #[default]
    None,
    Bus(OnBus),
    XEmbed,
}

pub struct Tray {
    app: Sender,
    on_event: OnTray,
    place: tokio::sync::Mutex<Place>,
}

const WHAT: &str = "a tray icon";

impl Tray {
    pub fn new(app: Sender, on_event: OnTray) -> Self {
        Self {
            app,
            on_event,
            place: tokio::sync::Mutex::default(),
        }
    }

    pub async fn available(&self, app: Option<&AppHandle>) -> bool {
        if let Ok(bus) = bus::session(WHAT).await
            && bus::has_owner(&bus, WATCHER).await
        {
            return true;
        }
        xembed(app).await
    }

    pub async fn set(&self, app: Option<&AppHandle>, icon: Option<TrayIcon>) -> Result<()> {
        let mut place = self.place.lock().await;
        if let Place::Bus(on) = &*place
            && on.bus.is_closed()
        {
            *place = Place::None;
        }
        let Some(icon) = icon else {
            return match std::mem::take(&mut *place) {
                Place::None => Ok(()),
                Place::Bus(on) => on.bus.close().await.map_err(failed),
                Place::XEmbed => match app {
                    Some(app) => on_main(app, None).await,
                    None => Ok(()),
                },
            };
        };
        match (&*place, app) {
            (Place::Bus(on), _) => return on.change(icon).await,
            (Place::XEmbed, Some(app)) => return on_main(app, Some(icon)).await,
            _ => {}
        }
        // Without a bus there may still be the older tray.
        if let Ok(bus) = bus::session(WHAT).await {
            let shown = Arc::new(Shown {
                app: self.app.clone(),
                on_event: self.on_event.clone(),
                now: Mutex::default(),
            });
            shown.change(icon.clone());
            let show = bus::in_time("the system tray", OnBus::show(bus, shown)).await?;
            if let Some(on) = show {
                *place = Place::Bus(on);
                return Ok(());
            }
        }
        match app {
            Some(app) if xembed(Some(app)).await => {
                on_main(app, Some(icon)).await?;
                *place = Place::XEmbed;
                Ok(())
            }
            _ => Err(Error::Unsupported(
                "a tray icon without a system tray (neither a StatusNotifier host nor an XEmbed \
                 tray is running; on GNOME install and enable the AppIndicator extension, \
                 gnome-shell-extension-appindicator)"
                    .into(),
            )),
        }
    }
}

async fn xembed(app: Option<&AppHandle>) -> bool {
    match app {
        Some(app) => app.call(|_| status_icon::has_tray()).await.unwrap_or(false),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc;
    use zbus::zvariant::{OwnedValue, Structure};

    fn items() -> Vec<MenuItem> {
        serde_json::from_str(
            r#"[{"id":"open","label":"&Open_it","accelerator":"CmdOrCtrl+O"},{"kind":3},
                {"label":"More","kind":4,"id":"never","submenu":[{"id":"deep","label":"Deep"},{"id":"off","disabled":true}]},
                {"id":"on","kind":1,"checked":true},{"id":"r","kind":2}]"#,
        )
        .expect("items")
    }

    #[test]
    fn items_have_numbers() {
        let items = items();
        let ids: Vec<_> = (1..8).map(|n| find(&items, n).map(|i| &*i.id)).collect();
        let want = ["open", "", "never", "deep", "off", "on", "r"];
        assert_eq!(ids, want.map(Some));
        assert!(
            find(&items, 0).is_none() && find(&items, 8).is_none() && find(&items, -1).is_none()
        );
        // The same numbers in the tree the host gets.
        let numbers = |nodes: &[Value<'static>]| -> Vec<i32> {
            let first = |v: &Value<'_>| match v {
                Value::Structure(s) => i32::try_from(&s.fields()[0]).expect("a number"),
                other => panic!("{other:?}"),
            };
            nodes.iter().map(first).collect()
        };
        let (_, root, top) = node(&items, 0).expect("the menu");
        assert_eq!(numbers(&top), [1, 2, 3, 6, 7]);
        assert_eq!(root["children-display"], Value::from("submenu"));
        let (_, _, below) = node(&items, 3).expect("a menu");
        assert_eq!(numbers(&below), [4, 5]);
        let nested = Structure::try_from(top[2].try_clone().expect("a copy")).expect("a node");
        let Value::Array(nested) = &nested.fields()[2] else {
            panic!("children");
        };
        assert_eq!(nested.len(), 2);
    }

    #[test]
    fn what_an_item_looks_like() {
        let items = items();
        let p = |n| properties(find(&items, n).expect("an item"));
        assert_eq!(p(1)["label"], Value::from("_Open__it"));
        let keys = vec![vec!["Control".to_owned(), "O".to_owned()]];
        assert_eq!(p(1)["shortcut"], Value::from(keys));
        assert_eq!(p(2)["type"], Value::from("separator"));
        assert_eq!(p(3)["children-display"], Value::from("submenu"));
        assert_eq!(p(5)["enabled"], Value::from(false));
        assert_eq!(p(6)["toggle-type"], Value::from("checkmark"));
        assert_eq!(p(6)["toggle-state"], Value::from(1));
        assert_eq!(p(7)["toggle-state"], Value::from(0));
    }

    #[test]
    fn names_on_the_bus() {
        assert_eq!(
            item_name(Some("a.b".into())),
            "a.b.StatusNotifierItem",
            "a sandbox"
        );
        for none in [None, Some(String::new())] {
            assert!(item_name(none).starts_with("org.kde.StatusNotifierItem-"));
        }
    }

    struct FakeWatcher(mpsc::UnboundedSender<String>);

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl FakeWatcher {
        fn register_status_notifier_item(&self, service: String) {
            let _ = self.0.send(service);
        }
    }

    async fn next<T>(from: &mut mpsc::UnboundedReceiver<T>) -> T {
        let next = tokio::time::timeout(Duration::from_secs(120), from.recv()).await;
        next.expect("in time").expect("open")
    }

    /// Plays the desktop, so it only runs on a bus made for it.
    #[tokio::test]
    async fn a_desktop_shows_the_icon() {
        if std::env::var("KRATE_TEST_BUS").as_deref() != Ok("1") {
            eprintln!("skipped: set KRATE_TEST_BUS=1 on a private session bus");
            return;
        }
        let (tx, mut events) = mpsc::unbounded_channel();
        let app = Sender {
            id: "a.b".into(),
            name: "App".into(),
        };
        let tray = Tray::new(app, Arc::new(move |e| drop(tx.send(e))));
        let png = crate::image::tests::png(1, 1, png::ColorType::Rgba, &[1, 2, 3, 4]);
        let icon = TrayIcon {
            tooltip: "Tip".into(),
            png: png.into(),
            menu: items(),
            ..TrayIcon::default()
        };
        tray.set(None, None).await.expect("nothing to remove");
        assert!(!tray.available(None).await);
        let e = tray.set(None, Some(icon.clone())).await;
        assert!(matches!(e, Err(Error::Unsupported(_))), "{e:?}");

        let (tx, mut registered) = mpsc::unbounded_channel();
        let desktop = Connection::session().await.expect("a bus");
        let objects = desktop.object_server();
        let served = objects.at("/StatusNotifierWatcher", FakeWatcher(tx)).await;
        served.expect("served");
        desktop.request_name(WATCHER).await.expect("the name");
        assert!(tray.available(None).await);
        tray.set(None, Some(icon.clone())).await.expect("shown");
        let service = next(&mut registered).await;

        let item = zbus::Proxy::new(&desktop, &*service, ITEM, "org.kde.StatusNotifierItem");
        let item = item.await.expect("the item");
        let title: String = item.get_property("Title").await.expect("a title");
        assert_eq!(title, "Tip");
        let pixmaps: Vec<Pixmap> = item.get_property("IconPixmap").await.expect("an image");
        assert_eq!(pixmaps, [(1, 1, vec![4, 1, 2, 3])]);
        let tip: (String, Vec<Pixmap>, String, String) =
            item.get_property("ToolTip").await.expect("a tooltip");
        assert_eq!(tip.2, "Tip");
        for (method, kind) in [
            ("Activate", TrayEventKind::Click),
            ("SecondaryActivate", TrayEventKind::MiddleClick),
            ("ContextMenu", TrayEventKind::RightClick),
        ] {
            item.call_method(method, &(1, 2)).await.expect(method);
            assert_eq!(next(&mut events).await, kind.into());
        }

        let menu = zbus::Proxy::new(&desktop, &*service, MENU, "com.canonical.dbusmenu");
        let menu = menu.await.expect("the menu");
        let mut updates = menu.receive_signal("LayoutUpdated").await.expect("heard");
        type Tree = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));
        let ask = (0, -1, Vec::<String>::new());
        let (revision, tree): Tree = menu.call("GetLayout", &ask).await.expect("a menu");
        assert_eq!((revision, tree.0, tree.2.len()), (1, 0, 5));
        let click = |n: i32| (n, "clicked", Value::from(0), 0u32);
        for (number, id) in [(4, Some("deep")), (3, None), (99, None), (6, Some("on"))] {
            let () = menu.call("Event", &click(number)).await.expect("taken");
            if let Some(id) = id {
                assert_eq!(next(&mut events).await, TrayEvent::menu(id));
            }
        }

        let changed = TrayIcon {
            title: "New".into(),
            menu: Vec::new(),
            ..icon
        };
        tray.set(None, Some(changed)).await.expect("changed");
        use futures_util::StreamExt;
        let update = updates.next().await.expect("told");
        assert_eq!(
            update.body().deserialize::<(u32, i32)>().expect("numbers"),
            (2, 0)
        );
        tray.set(None, None).await.expect("removed");
        let dbus = fdo::DBusProxy::new(&desktop).await.expect("the bus");
        let name = zbus::names::BusName::try_from(service).expect("a name");
        assert!(!dbus.name_has_owner(name).await.expect("an answer"));
    }
}
