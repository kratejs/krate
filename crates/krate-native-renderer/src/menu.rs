//! The menus of the app as the renderer keeps them.

use krate_doc::{MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};
use krate_native_platform::menu::{ItemKind, MenuItem, PageCommand};

/// What choosing an item does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Tells the app.
    App(String),
    /// Edits the page the menu belongs to.
    Page(PageCommand),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub action: Action,
    pub kind: ItemKind,
    pub disabled: bool,
    pub checked: bool,
    pub label: String,
    pub accelerator: String,
    pub children: Vec<Item>,
}

impl Item {
    pub fn command(command: PageCommand, label: &str, enabled: bool) -> Self {
        Self {
            action: Action::Page(command),
            kind: ItemKind::Normal,
            disabled: !enabled,
            checked: false,
            label: label.into(),
            accelerator: String::new(),
            children: Vec::new(),
        }
    }

    pub fn separator() -> Self {
        Self {
            kind: ItemKind::Separator,
            ..Self::command(PageCommand::Copy, "", false)
        }
    }

    /// The state it has once it was chosen.
    pub fn after_click(&self) -> bool {
        match self.kind {
            ItemKind::Check => !self.checked,
            ItemKind::Radio => true,
            _ => false,
        }
    }
}

pub fn items(of: &[MenuItem]) -> Vec<Item> {
    of.iter()
        .map(|i| Item {
            action: Action::App(i.id.clone()),
            kind: if i.is_submenu() {
                ItemKind::Submenu
            } else {
                i.kind
            },
            disabled: i.disabled,
            checked: i.checked,
            label: i.label.clone(),
            accelerator: i.accelerator.clone(),
            children: items(&i.submenu),
        })
        .collect()
}

/// The same for a menu of the system, which tells a choice by its number: see
/// [`nth`].
pub fn for_system(items: &[Item]) -> Vec<MenuItem> {
    items
        .iter()
        .map(|i| MenuItem {
            id: String::new(),
            label: i.label.clone(),
            kind: i.kind,
            accelerator: i.accelerator.clone(),
            disabled: i.disabled,
            checked: i.checked,
            submenu: for_system(&i.children),
        })
        .collect()
}

/// The item with a number, which counts what can be chosen in the order of the
/// tree.
pub fn nth(items: &[Item], number: usize) -> Option<&Item> {
    fn find<'a>(items: &'a [Item], left: &mut usize) -> Option<&'a Item> {
        for item in items {
            match item.kind {
                ItemKind::Separator => {}
                ItemKind::Submenu => {
                    if let Some(found) = find(&item.children, left) {
                        return Some(found);
                    }
                }
                _ if *left == 0 => return Some(item),
                _ => *left -= 1,
            }
        }
        None
    }
    find(items, &mut { number })
}

/// Changes the marks after the item at a path was chosen. The radio items next to
/// each other are one group.
pub fn mark(items: &mut [Item], path: &[usize], checked: bool) {
    let Some((&at, rest)) = path.split_first() else {
        return;
    };
    let Some(item) = items.get_mut(at) else {
        return;
    };
    if !rest.is_empty() {
        return mark(&mut item.children, rest, checked);
    }
    match item.kind {
        ItemKind::Check => item.checked = checked,
        ItemKind::Radio => {
            let is_radio = |i: &Item| i.kind == ItemKind::Radio;
            let before = items[..at].iter().rev().take_while(|i| is_radio(i)).count();
            let after = items[at..].iter().take_while(|i| is_radio(i)).count();
            for (i, item) in items.iter_mut().enumerate() {
                if i >= at - before && i < at + after {
                    item.checked = i == at;
                }
            }
        }
        _ => {}
    }
}

/// The path to the item with these keys that can be chosen.
pub fn with_keys(items: &[Item], key: &str, mods: u32) -> Option<Vec<usize>> {
    items.iter().enumerate().find_map(|(n, item)| {
        if item.disabled || item.kind == ItemKind::Separator {
            return None;
        }
        if item.kind == ItemKind::Submenu {
            let mut path = with_keys(&item.children, key, mods)?;
            path.insert(0, n);
            return Some(path);
        }
        let keys = parse_accelerator(&item.accelerator)?;
        (keys.0 == mods && keys.1 == key).then(|| vec![n])
    })
}

pub fn at_path<'a>(items: &'a [Item], path: &[usize]) -> Option<&'a Item> {
    let (&at, rest) = path.split_first()?;
    let item = items.get(at)?;
    if rest.is_empty() {
        Some(item)
    } else {
        at_path(&item.children, rest)
    }
}

/// The text of a label and its mnemonic: `&File` is "File" with `f`.
pub fn label(text: &str) -> (String, Option<char>) {
    let mut out = String::new();
    let mut mnemonic = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('&') => {
                out.push('&');
                chars.next();
            }
            Some(next) if mnemonic.is_none() => {
                mnemonic = next.to_lowercase().next();
            }
            _ => {}
        }
    }
    (out, mnemonic)
}

/// The modifier bits and the DOM key in lower case.
pub fn parse_accelerator(text: &str) -> Option<(u32, String)> {
    let mut mods = 0;
    // The key of `Ctrl++` is the plus itself.
    let text = text.trim();
    let (head, key) = match text.strip_suffix("++") {
        Some(head) => (head, "plus"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    for part in head.split('+').filter(|p| !p.is_empty()) {
        mods |= match part.trim().to_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" if cfg!(target_os = "macos") => MOD_META,
            "cmdorctrl" | "commandorcontrol" | "ctrl" | "control" => MOD_CTRL,
            "shift" => MOD_SHIFT,
            "alt" | "option" => MOD_ALT,
            "super" | "meta" | "win" | "cmd" | "command" => MOD_META,
            _ => return None,
        };
    }
    let key = key.trim().to_lowercase();
    let key = match key.as_str() {
        "" => return None,
        "plus" => "+",
        "minus" => "-",
        "space" => " ",
        "esc" => "escape",
        "return" => "enter",
        "up" => "arrowup",
        "down" => "arrowdown",
        "left" => "arrowleft",
        "right" => "arrowright",
        other => other,
    };
    Some((mods, key.to_owned()))
}

/// An accelerator as a menu shows it, in the order GTK writes one.
pub fn accelerator_label(text: &str) -> String {
    let Some((mods, key)) = parse_accelerator(text) else {
        return String::new();
    };
    let mut out = String::new();
    for (bit, name) in [
        (MOD_SHIFT, "Shift+"),
        (MOD_CTRL, "Ctrl+"),
        (MOD_ALT, "Alt+"),
        (MOD_META, "Super+"),
    ] {
        if mods & bit != 0 {
            out.push_str(name);
        }
    }
    let shown = match key.as_str() {
        " " => "Space",
        "arrowup" => "Up",
        "arrowdown" => "Down",
        "arrowleft" => "Left",
        "arrowright" => "Right",
        "enter" => "Return",
        other => other,
    };
    let mut chars = shown.chars();
    out.extend(chars.next().into_iter().flat_map(char::to_uppercase));
    out.push_str(chars.as_str());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Vec<Item> {
        let menu: Vec<MenuItem> = serde_json::from_str(json).expect("a menu");
        items(&menu)
    }

    #[test]
    fn labels_and_mnemonics() {
        for (text, want, mnemonic) in [
            ("&File", "File", Some('f')),
            ("Save &As...", "Save As...", Some('a')),
            ("Fish && Chips", "Fish & Chips", None),
            ("Plain", "Plain", None),
        ] {
            assert_eq!(label(text), (want.into(), mnemonic));
        }
    }

    #[test]
    fn accelerators_are_read_and_shown() {
        let main = if cfg!(target_os = "macos") {
            MOD_META
        } else {
            MOD_CTRL
        };
        for (text, mods, key) in [
            ("CmdOrCtrl+Shift+S", main | MOD_SHIFT, "s"),
            ("F5", 0, "f5"),
            ("Ctrl+Plus", MOD_CTRL, "+"),
            ("Ctrl++", MOD_CTRL, "+"),
            ("Alt+Left", MOD_ALT, "arrowleft"),
        ] {
            assert_eq!(parse_accelerator(text), Some((mods, key.into())), "{text}");
        }
        assert_eq!(parse_accelerator("Bogus+S"), None);
        for (text, want) in [
            ("Ctrl+Shift+S", "Shift+Ctrl+S"),
            ("Alt+F4", "Alt+F4"),
            ("Ctrl+Space", "Ctrl+Space"),
            ("", ""),
        ] {
            assert_eq!(accelerator_label(text), want);
        }
    }

    #[test]
    fn a_number_finds_its_item_as_the_system_counts() {
        let menu = read(
            r#"[{"id":"a"},{"kind":3},{"submenu":[{"id":"b","disabled":true},{"submenu":[{"id":"c"}]}]},{"id":"d","kind":1}]"#,
        );
        let id = |n| nth(&menu, n).map(|i| i.action.clone());
        let ids: Vec<_> = (0..5).map(id).collect();
        let want = ["a", "b", "c", "d"].map(|i| Some(Action::App(i.into())));
        assert_eq!((&ids[..4], &ids[4]), (&want[..], &None));
        let system = for_system(&menu);
        assert_eq!(system[2].submenu[1].submenu.len(), 1);
        assert!(system[2].is_submenu() && system[2].submenu[0].disabled);
    }

    #[test]
    fn a_radio_item_unchecks_its_run() {
        let mut menu = read(
            r#"[{"submenu":[{"kind":2,"checked":true},{"kind":2},{"kind":3},{"kind":2,"checked":true},{"kind":1}]}]"#,
        );
        let marks =
            |menu: &[Item]| -> Vec<bool> { menu[0].children.iter().map(|i| i.checked).collect() };
        mark(&mut menu, &[0, 1], true);
        assert_eq!(marks(&menu), [false, true, false, true, false]);
        mark(&mut menu, &[0, 4], true);
        assert_eq!(marks(&menu), [false, true, false, true, true]);
    }

    #[test]
    fn keys_find_only_what_can_be_chosen() {
        let menu = read(
            r#"[{"id":"a","accelerator":"Ctrl+A","disabled":true},
                {"submenu":[{"id":"b","accelerator":"Ctrl+B"}]},
                {"disabled":true,"submenu":[{"id":"c","accelerator":"Ctrl+C"}]}]"#,
        );
        let find = |key| with_keys(&menu, key, MOD_CTRL);
        assert_eq!((find("a"), find("c")), (None, None));
        let path = find("b").expect("an item");
        let item = at_path(&menu, &path).expect("the item");
        assert_eq!(item.action, Action::App("b".into()));
    }
}
