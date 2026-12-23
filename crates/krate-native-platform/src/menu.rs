//! Menus: the bar of the app, menus that pop up, and what a right click in a
//! webview does.

use serde::{Deserialize, Serialize};

#[cfg(any(windows, test))]
use crate::keys::Accelerator;
use crate::{ViewRef, WindowRef};

/// The number is what pages send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(from = "i64")]
pub enum ItemKind {
    #[default]
    Normal,
    Check,
    Radio,
    Separator,
    Submenu,
}

impl From<i64> for ItemKind {
    fn from(n: i64) -> Self {
        match n {
            1 => Self::Check,
            2 => Self::Radio,
            3 => Self::Separator,
            4 => Self::Submenu,
            _ => Self::Normal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct MenuItem {
    /// Names the item in events.
    pub id: String,
    /// `&` marks the letter that chooses it, `&&` is an ampersand.
    pub label: String,
    pub kind: ItemKind,
    /// Such as `CmdOrCtrl+Shift+S`.
    pub accelerator: String,
    pub disabled: bool,
    pub checked: bool,
    pub submenu: Vec<MenuItem>,
}

impl MenuItem {
    pub fn is_submenu(&self) -> bool {
        self.kind == ItemKind::Submenu
            || (!self.submenu.is_empty() && self.kind != ItemKind::Separator)
    }

    /// How many levels hang below the item.
    pub fn depth(&self) -> usize {
        1 + self.submenu.iter().map(Self::depth).max().unwrap_or(0)
    }
}

/// A line in the list of a select.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListEntry {
    pub label: String,
    /// It cannot be chosen, as the name of a group.
    pub disabled: bool,
    pub selected: bool,
    /// It belongs to a group.
    pub indent: bool,
}

impl ListEntry {
    /// The same as an item of a menu. The one with the mark is the choice.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn item(&self) -> MenuItem {
        MenuItem {
            kind: ItemKind::Radio,
            disabled: self.disabled,
            checked: self.selected,
            ..MenuItem::default()
        }
    }
}

/// A label with another mark for its letter, or with none. `escape` is text
/// that stands for a literal mark.
pub fn label(text: &str, mark: Option<(char, &str)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, mark) {
            ('&', _) if chars.next_if_eq(&'&').is_some() => out.push('&'),
            ('&', Some((mark, _))) => out.push(mark),
            ('&', None) => {}
            (c, Some((mark, escaped))) if c == mark => out.push_str(escaped),
            (c, _) => out.push(c),
        }
    }
    out
}

/// The items of a menu that can be clicked, by number: in the order of the
/// tree, without separators and items that open another menu. For toolkits
/// that tell of a click by a number and leave the marks to the app.
#[cfg(any(windows, target_os = "macos", test))]
#[derive(Debug, Default)]
pub(crate) struct Commands(Vec<Command>);

#[cfg(any(windows, target_os = "macos", test))]
#[derive(Debug)]
struct Command {
    id: String,
    kind: ItemKind,
    checked: bool,
    /// The radio items next to each other share one.
    group: usize,
}

#[cfg(any(windows, target_os = "macos", test))]
impl Commands {
    pub fn new(items: &[MenuItem]) -> Self {
        let mut all = Self::default();
        all.add(items, &mut 0);
        all
    }

    fn add(&mut self, items: &[MenuItem], group: &mut usize) {
        let mut last = ItemKind::Separator;
        for item in items {
            if item.kind != ItemKind::Radio || last != ItemKind::Radio {
                *group += 1;
            }
            last = item.kind;
            if item.is_submenu() {
                self.add(&item.submenu, group);
            } else if item.kind != ItemKind::Separator {
                self.0.push(Command {
                    id: item.id.clone(),
                    kind: item.kind,
                    checked: item.checked,
                    group: *group,
                });
            }
        }
    }

    /// The keys of the items that can be clicked, with their numbers.
    #[cfg(any(windows, test))]
    pub fn keys(items: &[MenuItem]) -> Vec<(Accelerator, usize)> {
        fn add(
            items: &[MenuItem],
            next: &mut usize,
            on: bool,
            keys: &mut Vec<(Accelerator, usize)>,
        ) {
            for item in items {
                let on = on && !item.disabled;
                if item.is_submenu() {
                    add(&item.submenu, next, on, keys);
                } else if item.kind != ItemKind::Separator {
                    let key = Accelerator::parse(&item.accelerator);
                    keys.extend(key.filter(|_| on).map(|key| (key, *next)));
                    *next += 1;
                }
            }
        }
        let mut keys = Vec::new();
        add(items, &mut 0, true, &mut keys);
        keys
    }

    /// The id and the new state of an item that was clicked, and every mark
    /// that changes with it.
    pub fn click(&mut self, number: usize) -> Option<(String, bool, Vec<(usize, bool)>)> {
        let (kind, group, was) = {
            let c = self.0.get(number)?;
            (c.kind, c.group, c.checked)
        };
        let mut marks = Vec::new();
        match kind {
            ItemKind::Check => marks.push((number, !was)),
            ItemKind::Radio => {
                for (i, c) in self.0.iter().enumerate() {
                    if c.kind == ItemKind::Radio && c.group == group && c.checked != (i == number) {
                        marks.push((i, i == number));
                    }
                }
            }
            _ => {}
        }
        for (i, checked) in &marks {
            self.0[*i].checked = *checked;
        }
        let c = &self.0[number];
        let toggles = matches!(kind, ItemKind::Check | ItemKind::Radio);
        Some((c.id.clone(), toggles && c.checked, marks))
    }
}

/// What a right click in a webview does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextMode {
    /// Shows the engine's own menu.
    #[default]
    Default,
    None,
    /// Shows nothing and sends [`crate::Event::ContextMenu`].
    Custom,
    /// Shows the engine's menu with more items at its end.
    Extend,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContextPolicy {
    pub mode: ContextMode,
    pub items: Vec<MenuItem>,
}

/// Whose context menu a policy is about. A view's own beats that of its
/// window, which beats that of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextOf {
    App,
    Window(WindowRef),
    View(ViewRef),
}

/// What was clicked. The positions are those of the view, as in a page's own
/// event, and of the window, as a menu that pops up takes them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextClick {
    pub x: i32,
    pub y: i32,
    pub window_x: i32,
    pub window_y: i32,
    /// `page`, and `link`, `image`, `media`, `editable` and `selection`.
    pub kinds: Vec<&'static str>,
    pub link_url: String,
    pub image_url: String,
    pub media_url: String,
    pub selection_text: String,
    pub misspelled: String,
    pub suggestions: Vec<String>,
    /// The webview has developer tools.
    pub inspectable: bool,
}

/// What a menu item can do in the page that was clicked last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageCommand {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Delete,
    Inspect,
    /// Adds the misspelled word to the dictionary.
    Learn,
    /// Puts text in place of the misspelled word.
    Replace(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_change_their_mark() {
        let gtk = Some(('_', "__"));
        assert_eq!(label("&File", gtk), "_File");
        assert_eq!(label("a_b && c", gtk), "a__b & c");
        assert_eq!(label("&File && &more", None), "File & more");
        assert_eq!(label("last &", None), "last ");
    }

    #[test]
    fn items_come_from_pages() {
        let items: Vec<MenuItem> = serde_json::from_str(
            r#"[{"id":"a","label":"A","kind":1,"checked":true},{"kind":3},{"label":"S","submenu":[{"id":"b"}]}]"#,
        )
        .expect("items");
        assert_eq!((items[0].kind, items[0].checked), (ItemKind::Check, true));
        assert_eq!(items[1].kind, ItemKind::Separator);
        assert!(items[2].is_submenu() && !items[0].is_submenu());
        assert_eq!(items[2].depth(), 2);
    }

    #[test]
    fn clicks_move_the_marks() {
        let items: Vec<MenuItem> = serde_json::from_str(
            r#"[{"id":"a"},{"kind":3},{"label":"S","submenu":[
                {"id":"wrap","kind":1},
                {"id":"s","kind":2,"checked":true},{"id":"m","kind":2},{"kind":3},
                {"id":"x","kind":2,"checked":true}
            ]},{"id":"z","kind":2,"checked":true}]"#,
        )
        .expect("items");
        let mut c = Commands::new(&items);
        assert_eq!(c.click(0), Some(("a".into(), false, vec![])));
        assert_eq!(c.click(1), Some(("wrap".into(), true, vec![(1, true)])));
        assert_eq!(c.click(1), Some(("wrap".into(), false, vec![(1, false)])));
        let marks = vec![(2, false), (3, true)];
        assert_eq!(c.click(3), Some(("m".into(), true, marks)));
        assert_eq!(c.click(3), Some(("m".into(), true, vec![])));
        assert_eq!(c.click(4), Some(("x".into(), true, vec![])));
        assert_eq!(c.click(6), None);
    }

    #[test]
    fn only_items_that_can_be_clicked_have_keys() {
        let items: Vec<MenuItem> = serde_json::from_str(
            r#"[{"accelerator":"Ctrl+A"},{"kind":3,"accelerator":"Ctrl+B"},
                {"submenu":[{"accelerator":"Ctrl+C","disabled":true},{"accelerator":"Ctrl+D"}]},
                {"disabled":true,"submenu":[{"accelerator":"Ctrl+E"}]},{"accelerator":"Ctrl+F"}]"#,
        )
        .expect("items");
        let keys = Commands::keys(&items);
        let keys: Vec<(String, usize)> = keys.iter().map(|(k, n)| (k.text(), *n)).collect();
        let want = [("Ctrl+A", 0), ("Ctrl+D", 2), ("Ctrl+F", 4)];
        assert_eq!(keys, want.map(|(k, n)| (k.to_owned(), n)));
    }
}
