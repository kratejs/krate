//! What a screen reader is told of a window, and what it can ask for. AccessKit's own
//! model of a tree takes the updates, as in an adapter.

use accesskit::{Action, ActionData, ActionRequest, NodeId, Role, TreeId};
use accesskit_consumer::NodeRef;
use krate_doc::{Button, MOD_ALT};
use krate_native_platform::menu::MenuItem;
use krate_native_platform::{WindowCommand, WindowRef};
use krate_native_renderer::window::{SurfaceEvent, WindowEvent};

use crate::paper::{Stage, play};

fn find(s: &Stage, role: Role, name: &str) -> Option<(NodeId, TreeId)> {
    let window = &s.windows()[0];
    let tree = window.tree.borrow();
    let state = tree.as_ref()?.state();
    let mut stack: Vec<NodeRef> = vec![state.root()];
    while let Some(node) = stack.pop() {
        if node.role() == role && node.label().unwrap_or_default() == name {
            return Some(node.locate());
        }
        stack.extend(node.children());
    }
    None
}

/// Role and name of what has the focus.
fn focus(s: &Stage) -> String {
    let window = &s.windows()[0];
    let tree = window.tree.borrow();
    let focus = tree.as_ref().and_then(|t| t.state().focus());
    let told = |n: NodeRef| format!("{:?} {}", n.role(), n.label().unwrap_or_default());
    focus.map(told).unwrap_or_default()
}

/// The texts, in their order.
fn texts(s: &Stage) -> Vec<String> {
    let window = &s.windows()[0];
    let tree = window.tree.borrow();
    let mut out = Vec::new();
    let Some(tree) = tree.as_ref() else {
        return out;
    };
    let mut stack: Vec<NodeRef> = vec![tree.state().root()];
    while let Some(node) = stack.pop() {
        if node.role() == Role::Label {
            out.extend(node.value());
        }
        stack.extend(node.children().rev());
    }
    out
}

#[track_caller]
fn ask(s: &Stage, w: WindowRef, role: Role, name: &str, action: Action, data: Option<ActionData>) {
    let (target_node, target_tree) = find(s, role, name).expect(name);
    let request = ActionRequest {
        action,
        target_tree,
        target_node,
        data,
    };
    s.app.window(w, WindowEvent::AccessAction(request));
}

const PAGE: &str = r#"<title>Page</title><h1>Hello</h1>
    <button id=b onclick="document.querySelector('h1').textContent='Pressed'">Go</button>
    <label>Name <input id=i></label><ul id=l><li>one</ul>
    <button id=more onclick="el('l').insertAdjacentHTML('beforeend','<li>two')">More</button>
    <button id=ask onclick="alert('Careful')">Ask</button>
    <select id=s aria-label=Choice><option>red<option>blue</select><a href=/two>Next</a>"#;

#[test]
fn a_window_tells_only_who_listens() {
    play(
        &[("/", PAGE), ("/two", "<title>Two</title><p>Other</p>")],
        |s| {
            let (w, v) = s.open("/");
            s.click(w, s.middle(v, "#b"), Button::Main);
            s.turn();
            assert_eq!(s.windows()[0].updates.get(), 0);

            s.app.window(w, WindowEvent::Focus(true));
            s.app.window(w, WindowEvent::Access(true));
            assert!(find(s, Role::RootWebArea, "Page").is_some());
            let title = WindowCommand::SetTitle("Renamed".into());
            s.desktop(move |d| d.control(w, title)).expect("a title");
            s.until("the title", || find(s, Role::Window, "Renamed").is_some());
            assert!(find(s, Role::Heading, "Pressed").is_some());

            // What it asks for is done as the user does it.
            ask(s, w, Role::Button, "More", Action::Click, None);
            s.until("the new row", || texts(s).contains(&"two".into()));
            ask(s, w, Role::TextInput, "Name", Action::Focus, None);
            s.until("the focus", || focus(s) == "TextInput Name");
            assert_eq!(
                s.query(v, "document.activeElement.id").as_deref(),
                Ok("\"i\"")
            );
            let value = ActionData::Value("typed".into());
            ask(s, w, Role::TextInput, "Name", Action::SetValue, Some(value));
            assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"typed\""));

            // Another page takes the place of this one.
            ask(s, w, Role::Link, "Next", Action::Click, None);
            s.until("the next page", || {
                find(s, Role::RootWebArea, "Two").is_some()
            });
            assert!(find(s, Role::RootWebArea, "Page").is_none());

            // An idle page has nothing to tell.
            for _ in 0..300 {
                s.turn();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let before = s.windows()[0].updates.get();
            for _ in 0..100 {
                s.turn();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(s.windows()[0].updates.get(), before);

            s.app.window(w, WindowEvent::Access(false));
            s.query(v, "document.body.textContent = 'quiet'")
                .expect("a change");
            s.turn();
            assert_eq!(s.windows()[0].updates.get(), before);
        },
    );
}

#[test]
fn menus_lists_and_dialogs_are_part_of_it() {
    play(&[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        let menu: Vec<MenuItem> = serde_json::from_str(
            r#"[{"label":"&File","submenu":[{"id":"open","label":"&Open"},{"id":"quit","label":"Quit"}]}]"#,
        )
        .expect("a menu");
        s.desktop(|d| d.set_app_menu(menu)).expect("a bar");
        s.app.window(w, WindowEvent::Focus(true));
        s.app.window(w, WindowEvent::Access(true));
        assert!(find(s, Role::MenuItem, "File").is_some());
        assert!(
            find(s, Role::RootWebArea, "").is_none(),
            "the bar is no page"
        );

        s.key(w, "f", MOD_ALT);
        s.until("the menu", || focus(s) == "MenuItem Open");
        let on = krate_native_renderer::window::Surface::id(&*s.kit.shown()[0]);
        s.app.surface(on, SurfaceEvent::Key("ArrowDown".into(), 0));
        s.until("the next item", || focus(s) == "MenuItem Quit");
        ask(s, w, Role::MenuItem, "Open", Action::Click, None);
        s.hears(r#"id: "open""#);
        s.until("the end of the menu", || {
            find(s, Role::MenuItem, "Open").is_none()
        });

        // The list of a select.
        ask(s, w, Role::ComboBox, "Choice", Action::Click, None);
        s.until("the list", || focus(s) == "ListBoxOption red");
        let on = krate_native_renderer::window::Surface::id(&*s.kit.shown()[0]);
        s.app.surface(on, SurfaceEvent::Key("ArrowDown".into(), 0));
        s.app.surface(on, SurfaceEvent::Key("Enter".into(), 0));
        assert_eq!(s.query(v, "el('s').value").as_deref(), Ok("\"blue\""));

        // A dialog that holds the page up is told all the same: its button is what
        // the reply presses.
        s.kit.replies.borrow_mut().push_back(SurfaceEvent::Paint);
        s.kit
            .replies
            .borrow_mut()
            .push_back(SurfaceEvent::Key("Enter".into(), 0));
        std::thread::sleep(std::time::Duration::from_millis(100));
        ask(s, w, Role::Button, "Ask", Action::Click, None);
        let focuses = s.windows()[0].focuses.borrow().clone();
        assert!(focuses.contains(&"Button OK".into()), "{focuses:?}");
        s.until("the end of the dialog", || {
            find(s, Role::AlertDialog, "Careful").is_none()
        });
    });
}
