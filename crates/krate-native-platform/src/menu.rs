//! Menus: the bar of the app, menus that pop up, and what a right click in a
//! webview does.

use serde::{Deserialize, Serialize};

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
}
