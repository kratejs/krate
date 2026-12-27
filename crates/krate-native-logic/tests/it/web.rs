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

#[test]
fn a_member_only_a_part_has_brings_the_part() {
    for source in [
        "label.getComputedTextLength()",
        "v.loop = true",
        "if (v.muted) f()",
        "const { muted } = v",
        "v['loop']",
    ] {
        assert!(names(source).contains(&"web_elements"), "{source}");
    }
    assert!(names("const loop = () => 0; loop(); const a = { loop: 1 }").is_empty());
}

/// The animations of scripts are in an app only when its scripts ask for them.
#[test]
fn an_app_without_animations_is_built_without_them() {
    let has = |source| names(source).contains(&"web_animations");
    assert!(!has("document.body.append(document.createElement('div'))"));
    assert!(!has("const a = { play() {}, duration: 2 }; a.play()"));
    assert!(has("box.animate({ opacity: 0 }, 100)"));
    assert!(has("document.timeline.currentTime"));
}
