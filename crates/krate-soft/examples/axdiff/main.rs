//! Keyboard input, rendered pixels and the same accessibility updates sent to
//! the window adapter. The only target is an in-process test window.

#[allow(dead_code)]
#[path = "../../../krate-native-renderer/tests/it/paper.rs"]
mod paper;

#[cfg_attr(target_os = "linux", path = "atspi.rs")]
#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(windows, path = "uia.rs")]
mod platform;

use accesskit_consumer::{NodeRef, common_filter};
use krate_doc::control::parse_key;
use krate_native_renderer::window::WindowEvent;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

struct Observe;

impl accesskit::ActionHandler for Observe {
    fn do_action(&mut self, _: accesskit::ActionRequest) {
        panic!("inspection requested an action");
    }
}

fn snapshot(node: NodeRef) -> Value {
    let children: Vec<_> = node
        .filtered_children(common_filter)
        .map(snapshot)
        .collect();
    let mut data = json!({
        "role": format!("{:?}", node.role()),
        "name": node.label().unwrap_or_default(),
        "id": node.html_id(),
        "value": node.value(),
        "description": node.description(),
        "focused": node.is_focused(),
        "focusable": node.is_focusable(&common_filter),
        "disabled": node.is_disabled(),
        "required": node.is_required(),
        "readonly": node.data().is_read_only(),
        "invalid": node.data().invalid().map(|s| format!("{s:?}").to_lowercase()),
        "modal": node.is_modal(),
        "live": node.data().live().map(|s| format!("{s:?}").to_lowercase()),
        "atomic": node.is_live_atomic(),
        "bounds": node.bounding_box().map(|r| [r.x0, r.y0, r.x1, r.y1]),
        "children": children,
    });
    data.as_object_mut()
        .unwrap()
        .retain(|_, v| !v.is_null() && v != false);
    data
}

fn capture(window: &paper::PaperWindow, path: &Path) {
    let (w, h) = window.size.get();
    let file = fs::File::create(path).expect("a screenshot");
    let mut png = png::Encoder::new(file, w, h);
    png.set_color(png::ColorType::Rgba);
    png.write_header()
        .unwrap()
        .write_image_data(&window.picture.borrow())
        .unwrap();
}

fn run(path: &Path, page: &str, steps: Vec<(String, String)>) {
    let dir = path.join(page);
    fs::create_dir_all(&dir).expect("evidence folder");
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../krate-doc/tools/axdiff/pages")
            .join(format!("{page}.html")),
    )
    .unwrap();
    paper::play_under(
        "",
        Default::default(),
        false,
        false,
        &[("/", &html)],
        move |s| {
            let (w, v) = s.open("/");
            let window = s.windows().remove(0);
            let mut adapter = platform::Inspector::new();
            window.access_log.replace(Some(Vec::new()));
            s.send(w, WindowEvent::Focus(true));
            s.send(w, WindowEvent::Access(true));
            let mut results = Vec::new();
            for (i, (key, target)) in steps.iter().enumerate() {
                let (mods, name) = parse_key(key);
                let before = window.updates.get();
                s.key(w, &name, mods);
                // End positions the caret without changing any exposed value.
                s.until(&format!("{key} to {target}"), || {
                    let tree = window.tree.borrow();
                    let focus = tree.as_ref().and_then(|t| t.state().focus());
                    focus.is_some_and(|n| n.html_id() == Some(target))
                        && (key == "End" || window.updates.get() > before)
                });
                let active = s
                    .query(
                        v,
                        r#"(() => {
                const field = document.activeElement;
                const r = field.getBoundingClientRect();
                return { id: field.id, visible: field.matches(':focus-visible'),
                    rect: [r.left, r.top, r.right, r.bottom] };
            })()"#,
                    )
                    .expect("active element");
                s.turn();
                let active: Value = serde_json::from_str(&active).unwrap();
                let tree = window.tree.borrow();
                let root = tree.as_ref().unwrap().state().root();
                let updates = window.access_log.replace(Some(Vec::new())).unwrap();
                let platform = adapter.inspect(updates);
                capture(&window, &dir.join(format!("native-{i}.png")));
                results.push(json!({ "key": key, "active": active, "tree": snapshot(root), "platform": platform }));
                fs::write(
                    dir.join("native.json"),
                    serde_json::to_vec_pretty(&results).unwrap(),
                )
                .unwrap();
            }
        },
    );
}

fn main() {
    let out = PathBuf::from(std::env::args_os().nth(1).expect("output directory"));
    let steps: std::collections::BTreeMap<String, Vec<(String, String)>> =
        serde_json::from_str(include_str!("../../../krate-doc/tools/axdiff/steps.json")).unwrap();
    for (page, keys) in steps {
        eprintln!("axdiff: {page}");
        run(&out, &page, keys);
    }
}
