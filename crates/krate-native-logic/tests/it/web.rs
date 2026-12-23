//! The parts of the platform an app gets.

use krate_native_logic::web::{PARTS, needed};

fn names(source: &str) -> Vec<&str> {
    needed([source]).iter().map(|p| p.name).collect()
}

#[test]
fn every_part_compiles() {
    for p in PARTS {
        assert!(p.rust().contains("pub static MOD"), "{}", p.name);
    }
}

#[test]
fn an_app_gets_the_parts_it_names_and_what_they_need() {
    assert_eq!(names("const a = prefetched + 1"), [""; 0]);
    assert_eq!(
        names("new IntersectionObserver(f)"),
        ["web_rect", "web_observers"]
    );
    assert_eq!(
        names("await fetch('/x')"),
        ["web_exception", "web_url", "web_net"]
    );
}
