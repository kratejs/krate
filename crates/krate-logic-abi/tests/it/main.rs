//! What goes in on one side of the border comes out on the other.
#![allow(unsafe_code)]

use krate_logic_abi::*;
use std::cell::RefCell;

#[derive(Default)]
struct Fake(RefCell<Vec<String>>);

impl Host for Fake {
    fn parent(&self, node: Node) -> Option<Node> {
        (node.0 > 1).then(|| Node(node.0 - 1))
    }
    fn insert(&self, parent: Node, node: Node, before: Option<Node>) -> u32 {
        self.0
            .borrow_mut()
            .push(format!("{parent:?} {node:?} {before:?}"));
        inserted::NO_CHILD
    }
    fn attribute(&self, _: Node, name: &str) -> Option<String> {
        (name != "none").then(|| name.repeat(2))
    }
    fn attributes(&self, _: Node) -> Vec<String> {
        vec!["a".into(), String::new(), "h\u{e9}".into()]
    }
    fn query(&self, scope: Node, selector: &str, limit: u32) -> Option<Vec<Node>> {
        (selector != "[").then(|| (0..limit as u64).map(|i| Node(scope.0 + i)).collect())
    }
    fn matches(&self, _: Node, _: &str) -> i32 {
        -1
    }
    fn viewport(&self) -> Vec<f64> {
        vec![1280.0, -0.5, f64::INFINITY]
    }
    fn store(&self, kind: u32, key: Option<&str>, value: Option<&str>) {
        self.0
            .borrow_mut()
            .push(format!("{kind} {key:?} {value:?}"));
    }
    fn fetch(&self, id: u32, _: &str, _: &str, _: &str, body: Option<&[u8]>) {
        self.0.borrow_mut().push(format!("{id} {body:?}"));
    }
    fn checked(&self, node: Node) -> Option<bool> {
        [None, Some(false), Some(true)][node.0 as usize]
    }
    fn clipboard(&self) -> Option<String> {
        Some(self.0.borrow_mut().drain(..).collect::<Vec<_>>().join("; "))
    }
    fn random(&self, bytes: u32) -> Vec<u8> {
        (0..bytes as u8).collect()
    }
    fn now(&self) -> f64 {
        12.5
    }
}

#[test]
fn every_kind_of_argument_and_answer_crosses() {
    let table = serve_host(Box::new(Fake::default()));
    // SAFETY: made in the line above and never freed.
    let h = unsafe { RemoteHost::new(table) };
    assert_eq!(
        (h.parent(Node(1)), h.parent(Node(9))),
        (None, Some(Node(8)))
    );
    assert_eq!(h.insert(Node(1), Node(2), None), inserted::NO_CHILD);
    assert_eq!(
        h.insert(Node(1), Node(2), Some(Node(0))),
        inserted::NO_CHILD
    );
    assert_eq!(h.attribute(Node(1), "none"), None);
    assert_eq!(h.attribute(Node(1), "").as_deref(), Some(""));
    assert_eq!(
        h.attribute(Node(1), "\u{fc}x").as_deref(),
        Some("\u{fc}x\u{fc}x")
    );
    assert_eq!(h.attributes(Node(1)), ["a", "", "h\u{e9}"]);
    assert_eq!(h.query(Node(5), "p", 2), Some(vec![Node(5), Node(6)]));
    assert_eq!(h.query(Node(5), "p", 0), Some(vec![]));
    assert_eq!(h.query(Node(5), "[", 2), None);
    assert_eq!(h.matches(Node(1), "p"), -1);
    assert_eq!(h.viewport(), [1280.0, -0.5, f64::INFINITY]);
    assert_eq!(
        [0, 1, 2].map(|n| h.checked(Node(n))),
        [None, Some(false), Some(true)]
    );
    h.store(1, Some(""), None);
    h.fetch(7, "GET", "/", "", Some(&[]));
    h.fetch(8, "GET", "/", "", None);
    assert_eq!(
        h.clipboard().unwrap(),
        "Node(1) Node(2) None; Node(1) Node(2) Some(Node(0)); 1 Some(\"\") None; 7 Some([]); 8 None"
    );
    assert_eq!(h.random(3), [0, 1, 2]);
    assert_eq!(h.now(), 12.5);
}

#[test]
fn logic_crosses_the_same_way() {
    struct Page;
    impl Logic for Page {
        fn open(&self, page: &str) -> bool {
            page == "index.html"
        }
        fn event(
            &self,
            kind: &str,
            target: Node,
            cancelable: bool,
            data: &[f64],
            text: &str,
        ) -> u32 {
            assert_eq!(
                (kind, target, cancelable, data, text),
                ("keydown", Node(3), true, &[1.0, 2.5][..], "a")
            );
            outcome::PREVENTED | outcome::HANDLED
        }
    }
    // SAFETY: made here and never freed.
    let l = unsafe { RemoteLogic::new(serve_logic(Box::new(Page))) };
    assert!(l.open("index.html") && !l.open("other.html"));
    assert_eq!(l.event("keydown", Node(3), true, &[1.0, 2.5], "a"), 3);
}

/// A panic on either side stays on its side.
#[test]
fn a_panic_does_not_cross() {
    let table = serve_host(Box::new(Fake::default()));
    // SAFETY: made in the line above and never freed.
    let h = unsafe { RemoteHost::new(table) };
    // An operation of the host that nobody wrote, and one that panics: the
    // caller unwinds, with the name of the operation.
    let failed = |f: &dyn Fn()| {
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        panic_message(panic.expect_err("a panic").as_ref())
    };
    assert_eq!(
        failed(&|| h.close()),
        "in `close`: the native renderer has no `close` for compiled pages yet"
    );
    assert!(failed(&|| _ = h.checked(Node(7))).starts_with("in `checked`: index out of bounds"));
    // An operation a newer library has.
    // SAFETY: as above.
    let reply = unsafe { &*table }.ask(9999, &[]);
    assert!(reply.failed.expect("refused").contains("newer version"));
    // The host still answers.
    assert_eq!(h.now(), 12.5);

    struct Broken(RefCell<u32>);
    impl Logic for Broken {
        fn pump(&self) -> f64 {
            *self.0.borrow_mut() += 1;
            panic!("broken {}", self.0.borrow())
        }
        fn open(&self, _: &str) -> bool {
            true
        }
    }
    // SAFETY: made here and never freed.
    let l = unsafe { RemoteLogic::new(serve_logic(Box::new(Broken(RefCell::new(0))))) };
    assert!(l.open("a") && l.fault().is_none());
    assert_eq!(l.pump(), 0.0);
    // Nothing is asked of it after that.
    assert!(!l.open("a"));
    assert_eq!(l.pump(), 0.0);
    let fault = l.revive().expect("a fault");
    assert_eq!(
        (fault.operation, fault.message.as_str()),
        ("pump", "broken 1")
    );
    assert!(l.open("a"));
}

#[test]
fn a_script_with_only_a_text_has_an_address() {
    use krate_logic_abi::{script_hash, script_text, script_url};
    for (text, module) in [
        ("a = 1 % 2, 'é';\n", false),
        ("", true),
        ("import 'x'", true),
    ] {
        let url = script_url(text, module);
        assert!(url.is_ascii() && !url.contains([' ', '\n']));
        assert_eq!(script_text(&url), Some((text.to_string(), module)));
    }
    assert_eq!(script_text("https://a.example/x.js"), None);
    assert_ne!(script_hash("a"), script_hash("b"));
}

/// The numbers of operations are part of the interface: this list only grows,
/// at its end, and `VERSION` with it.
#[test]
fn numbers_stay() {
    assert_eq!(VERSION, 8);
    assert_eq!((HostOp::ALL[0], HostOp::ALL.len()), ("node_type", 128));
    assert_eq!(&HostOp::ALL[126..], &["show_picker", "svg_text_metrics"]);
    assert_eq!((LogicOp::ALL[0], LogicOp::ALL.len()), ("open", 17));
}
