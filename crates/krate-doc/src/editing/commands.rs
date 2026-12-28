//! What the keys of editing do, and the commands of `document.execCommand` and of menus.

use super::field::{self, delete_type, Over};
use super::flow::{self, Kind};
use super::rich::{self, block_of, is_block, tag, Rich};
use super::sel::{self, Toward, Unit};
use super::transfer::{Format, Item, Mode, Transfer, HTML, TEXT};
use super::undo::{snap, Join};
use super::{edit_attribute, focused, focused_field, html, index_of, length, plain_only, Edit, Editor};
use crate::events::{UserEvent, UserKind, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};

/// The modifier of the keys of commands.
pub const ACTION: u32 = if cfg!(target_os = "macos") { MOD_META } else { MOD_CTRL };
/// The one of keys that go by words.
const BY_WORDS: u32 = if cfg!(target_os = "macos") { MOD_ALT } else { MOD_CTRL };

/// The commands `document.queryCommandSupported` knows.
const COMMANDS: &[&str] = &[
    "backcolor",
    "bold",
    "copy",
    "createlink",
    "cut",
    "defaultparagraphseparator",
    "delete",
    "forecolor",
    "formatblock",
    "forwarddelete",
    "indent",
    "inserthorizontalrule",
    "inserthtml",
    "insertimage",
    "insertlinebreak",
    "insertorderedlist",
    "insertparagraph",
    "inserttext",
    "insertunorderedlist",
    "italic",
    "outdent",
    "paste",
    "redo",
    "removeformat",
    "selectall",
    "strikethrough",
    "stylewithcss",
    "subscript",
    "superscript",
    "underline",
    "undo",
    "unlink",
    "unselect",
];

// What was deleted last to an end of a line, one for the app.
thread_local! {
    static KILLED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Where a command goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Field(NodeId),
    Rich(NodeId),
    None,
}

/// An inline style: the name of its command, its element, others that look the same, and
/// its input type.
const STYLES: &[(&str, &str, &[&str], &str)] = &[
    ("bold", "b", &["strong"], "formatBold"),
    ("italic", "i", &["em"], "formatItalic"),
    ("underline", "u", &["ins"], "formatUnderline"),
    ("strikethrough", "strike", &["s", "del"], "formatStrikeThrough"),
    ("subscript", "sub", &[], "formatSubscript"),
    ("superscript", "sup", &[], "formatSuperscript"),
];

type Style = &'static (&'static str, &'static str, &'static [&'static str], &'static str);

fn style_named(name: &str) -> Option<Style> {
    STYLES.iter().find(|s| s.0 == name)
}

/// The element that gives a node a style.
fn styled_by(doc: &BaseDocument, node: NodeId, style: Style) -> Option<NodeId> {
    let mut at = Some(node);
    while let Some(id) = at {
        let t = tag(doc, id);
        if t == style.1 || style.2.contains(&t) {
            return Some(id);
        }
        if edit_attribute(doc, id).is_some() {
            return None;
        }
        at = doc.get_node(id).and_then(|n| n.parent);
    }
    None
}

impl Editor<'_> {
    fn target(&self) -> Target {
        if let Some(f) = focused_field(self.doc) {
            return Target::Field(f);
        }
        sel::typing_host(self.doc).map_or(Target::None, Target::Rich)
    }

    /// The default action of a key that went down. True when it was one of editing or
    /// selecting.
    pub fn key(&mut self, key: &str, mods: u32) -> bool {
        let shift = mods & MOD_SHIFT != 0;
        let action = mods & ACTION != 0;
        let others = mods & !(ACTION | MOD_SHIFT);
        // Key-only hosts do not receive AppKit's movement selectors.
        // Use the usual caret and read-only selection rules below.
        if cfg!(target_os = "macos") && action && others == 0 && matches!(key, "ArrowUp" | "ArrowDown") {
            let edge = if key == "ArrowUp" { "Home" } else { "End" };
            return self.key(edge, (mods & MOD_SHIFT) | BY_WORDS);
        }
        if action && others == 0 {
            match key.to_lowercase().as_str() {
                "a" if !shift => return self.select_all(),
                "c" if !shift => return self.copy(false),
                "x" if !shift => return self.copy(true),
                "v" => return self.ask_paste(shift),
                "z" if shift => return self.redo(),
                "z" => return self.undo(),
                "y" if !shift && cfg!(not(target_os = "macos")) => return self.redo(),
                "insert" if !shift => return self.copy(false),
                _ => {}
            }
            if let Target::Rich(host) = self.target()
                && !shift
                && !plain_only(self.doc, host)
            {
                let style = match key.to_lowercase().as_str() {
                    "b" => "bold",
                    "i" => "italic",
                    "u" => "underline",
                    _ => "",
                };
                if let Some(style) = style_named(style) {
                    return self.toggle_style(host, style);
                }
            }
        }
        if shift && mods == MOD_SHIFT {
            match key {
                "Insert" => return self.ask_paste(false),
                "Delete" if self.target() != Target::None => return self.copy(true) || self.delete_key(true, mods),
                _ => {}
            }
        }
        if mods & !(MOD_SHIFT | BY_WORDS) != 0 && !matches!(key, "Backspace" | "Delete") {
            return false;
        }
        let words = mods & BY_WORDS != 0;
        if let Target::Field(f) = self.target() {
            return match key {
                "Backspace" | "Delete" => self.delete_key(key == "Delete", mods),
                _ => {
                    self.flush();
                    self.field_key(f, key, shift, words)
                }
            };
        }
        match key {
            "Backspace" | "Delete" => self.delete_key(key == "Delete", mods),
            "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End" | "PageUp" | "PageDown" => {
                self.move_key(key, shift, words)
            }
            _ => false,
        }
    }

    fn delete_key(&mut self, forward: bool, mods: u32) -> bool {
        let over = if mods & BY_WORDS != 0 {
            if mods & MOD_SHIFT != 0 { Over::Line } else { Over::Word }
        } else if cfg!(target_os = "macos") && mods & MOD_META != 0 {
            Over::Line
        } else {
            Over::Character
        };
        self.delete(forward, over)
    }

    /// Deletes what is selected, or what is before or after the caret.
    pub fn delete(&mut self, forward: bool, over: Over) -> bool {
        match self.target() {
            Target::Field(f) => {
                self.delete_in_field(f, forward, over);
                true
            }
            Target::Rich(host) => {
                self.delete_rich(host, forward, over);
                true
            }
            Target::None => false,
        }
    }

    fn move_key(&mut self, key: &str, shift: bool, words: bool) -> bool {
        let host = sel::typing_host(self.doc);
        // Without a caret only a selection moves, by its end.
        if host.is_none() && !(shift && sel::selection(self.doc).is_some_and(|(a, f)| a != f)) {
            return false;
        }
        let (toward, unit) = match (key, words) {
            ("ArrowLeft", false) => (Toward::Left, Unit::Character),
            ("ArrowRight", false) => (Toward::Right, Unit::Character),
            ("ArrowLeft", true) => (Toward::Left, Unit::Word),
            ("ArrowRight", true) => (Toward::Right, Unit::Word),
            ("ArrowUp", false) => (Toward::Backward, Unit::Line),
            ("ArrowDown", false) => (Toward::Forward, Unit::Line),
            ("ArrowUp", true) => (Toward::Backward, Unit::Paragraph),
            ("ArrowDown", true) => (Toward::Forward, Unit::Paragraph),
            ("Home", false) => (Toward::Backward, Unit::LineEdge),
            ("End", false) => (Toward::Forward, Unit::LineEdge),
            ("Home", true) => (Toward::Backward, Unit::Document),
            ("End", true) => (Toward::Forward, Unit::Document),
            ("PageUp" | "PageDown", _) => {
                let lines = (sel::viewport(self.doc).1 / 24.0 * 0.875).max(1.0) as usize;
                let toward = if key == "PageUp" { Toward::Backward } else { Toward::Forward };
                for _ in 0..lines {
                    self.modify(shift, toward, Unit::Line);
                }
                self.state().undo.close();
                return true;
            }
            _ => return false,
        };
        self.modify(shift, toward, unit);
        self.state().undo.close();
        true
    }

    /// Enter. True when something takes it.
    pub fn enter(&mut self, shift: bool) -> bool {
        match self.target() {
            Target::Field(f) if field::is_multiline(self.doc, f) => {
                let edit = Edit::new("insertLineBreak");
                if self.insert_in_field(f, "\n", &edit, true) {
                    let s = field::selection(self.doc, f);
                    let after = s.map_or("", |s| &field::text(self.doc, f)[s.focus..]);
                    let empty = after.is_empty() || after.starts_with('\n');
                    self.line_broke(empty);
                }
                true
            }
            Target::Field(f) => {
                if field::writable(self.doc, f) {
                    let edit = Edit::new("insertLineBreak");
                    if !self.before_input(f, &edit) {
                        return true;
                    }
                }
                self.tell(&UserEvent {
                    target: f,
                    name: "",
                    bubbles: false,
                    cancelable: false,
                    kind: UserKind::Submit,
                });
                if !self.out.scripted() {
                    self.doc.submit_implicitly(f);
                }
                true
            }
            Target::Rich(host) => {
                self.break_line(host, shift || plain_only(self.doc, host));
                true
            }
            Target::None => false,
        }
    }

    fn break_line(&mut self, host: NodeId, soft: bool) -> bool {
        let edit = Edit::new(if soft { "insertLineBreak" } else { "insertParagraph" });
        let done = self.edit_rich(host, None, &edit, Join::Typing, |rich, at| {
            if soft {
                rich.insert_break(at)
            } else {
                rich.split_paragraph(at)
            }
        });
        self.flush();
        let empty = sel::positions(self.doc).is_none_or(|(flow, _, f)| {
            f >= flow.len() || flow.filler(f) || matches!(&*flow.text(f, flow.next(f)), "" | "\n")
        });
        self.line_broke(empty);
        done
    }

    /// What is typed in a new line is undone on its own, but for the first of it in
    /// an empty line, which goes with the break.
    fn line_broke(&mut self, empty: bool) {
        let undo = &mut self.state().undo;
        if empty { undo.broke() } else { undo.close() }
    }

    /// Text that was typed.
    pub fn type_text(&mut self, text: &str) -> bool {
        self.put_text(text, "insertText", None, true)
    }

    /// Text at the caret, or in the place of the selection.
    pub(crate) fn put_text(&mut self, text: &str, input_type: &'static str, transfer: Option<&Transfer>, typing: bool) -> bool {
        match self.target() {
            Target::Field(f) => {
                let edit = Edit::text(input_type, text);
                self.insert_in_field(f, text, &edit, typing);
                true
            }
            Target::Rich(host) => {
                let edit = Edit {
                    data: transfer.is_none().then_some(text),
                    transfer,
                    ..Edit::new(input_type)
                };
                let style = std::mem::take(&mut self.state().style);
                let join = if typing { Join::Typing } else { Join::No };
                let plain = plain_only(self.doc, host);
                self.edit_rich(host, None, &edit, join, |rich, at| {
                    let at = apply_pending(rich, at, &style);
                    rich.exact = !style.is_empty();
                    insert_lines(rich, at, text, plain)
                });
                true
            }
            Target::None => false,
        }
    }

    fn delete_rich(&mut self, host: NodeId, forward: bool, over: Over) {
        self.flush();
        let Some((flow, a, f)) = sel::positions(self.doc) else {
            return;
        };
        let selected = a != f;
        let edit = Edit::new(delete_type(forward, over, selected));
        if selected {
            self.edit_rich(host, None, &edit, Join::No, |_, at| at);
            return;
        }
        let end = flow.len();
        let to = match (over, forward) {
            (Over::Character, true) => flow.next(f),
            (Over::Character, false) => {
                let c = f.checked_sub(1).and_then(|i| flow.chars.get(i));
                if c.is_some_and(|c| c.kind == Kind::Text) {
                    let from = f.saturating_sub(40);
                    let run = flow.chars[from..f].iter().rev().take_while(|c| c.kind == Kind::Text).count();
                    let text: String = flow.chars[f - run..f].iter().map(|c| c.c).collect();
                    let cut = super::words::backspace(&text, text.len());
                    f - text[cut..].chars().count()
                } else {
                    flow.previous(f)
                }
            }
            (Over::Word, true) => flow.next_word(f),
            (Over::Word, false) => flow.previous_word(f),
            (Over::Line, true) => flow.line(self.doc, f, true).1,
            (Over::Line, false) => flow.line(self.doc, f, true).0,
        };
        let to = to.min(end);
        if to == f {
            // At the edge of the editor only the look of the line can go.
            if !forward && (self.unlist(host, &edit) || self.drop_line(host, &edit)) {
                return;
            }
            self.before_input(host, &edit);
            return;
        }
        if !forward && flow.chars.get(f - 1).is_some_and(|c| c.kind == Kind::Gap) && self.unlist(host, &edit) {
            return;
        }
        self.edit_rich(host, Some((f.min(to), f.max(to))), &edit, over.join(), |_, at| at);
    }

    /// Backspace in an empty item of a list: it becomes a paragraph.
    fn unlist(&mut self, host: NodeId, edit: &Edit<'_>) -> bool {
        let Some((place, _)) = sel::selection(self.doc) else {
            return false;
        };
        let item = block_of(self.doc, place.node, host);
        if tag(self.doc, item) != "li" || !rich::collapsed_line(self.doc, item) || index_of_element(self.doc, item) != 0 {
            return false;
        }
        self.edit_rich(host, None, edit, Join::Deleting, |rich, _| rich.leave_list(item))
    }

    /// Backspace in the only line of an editor, which is empty: its block goes.
    fn drop_line(&mut self, host: NodeId, edit: &Edit<'_>) -> bool {
        let Some((place, _)) = sel::selection(self.doc) else {
            return false;
        };
        let block = block_of(self.doc, place.node, host);
        if block == host || !rich::collapsed_line(self.doc, block) {
            return false;
        }
        self.edit_rich(host, None, edit, Join::Deleting, |rich, _| {
            let place = rich.front(block);
            rich.remove(block);
            place
        })
    }

    /// What a command of the key bindings of macOS does. True when it is known.
    pub fn mac_command(&mut self, name: &str) -> bool {
        let deletion = match name {
            "deleteBackward:" | "deleteBackwardByDecomposingPreviousCharacter:" => Some((false, Over::Character)),
            "deleteForward:" => Some((true, Over::Character)),
            "deleteWordBackward:" => Some((false, Over::Word)),
            "deleteWordForward:" => Some((true, Over::Word)),
            "deleteToBeginningOfLine:" | "deleteToBeginningOfParagraph:" => Some((false, Over::Line)),
            "deleteToEndOfLine:" | "deleteToEndOfParagraph:" => Some((true, Over::Line)),
            _ => None,
        };
        if let Some((forward, over)) = deletion {
            if over == Over::Line {
                self.kill(forward);
            }
            return self.delete(forward, over);
        }
        match name {
            "insertNewline:" | "insertParagraphSeparator:" => return self.enter(false),
            "insertLineBreak:" => return self.enter(true),
            "selectAll:" => return self.select_all(),
            "yank:" => {
                let text = KILLED.with(|k| k.borrow().clone());
                return !text.is_empty() && self.put_text(&text, "insertFromYank", None, false);
            }
            _ => {}
        }
        let (name, extend) = match name.strip_suffix("AndModifySelection:") {
            Some(name) => (name, true),
            None => (name.strip_suffix(':').unwrap_or(name), false),
        };
        let (toward, unit, key, words) = match name {
            "moveLeft" => (Toward::Left, Unit::Character, "ArrowLeft", false),
            "moveRight" => (Toward::Right, Unit::Character, "ArrowRight", false),
            "moveBackward" => (Toward::Backward, Unit::Character, "ArrowLeft", false),
            "moveForward" => (Toward::Forward, Unit::Character, "ArrowRight", false),
            "moveUp" => (Toward::Backward, Unit::Line, "ArrowUp", false),
            "moveDown" => (Toward::Forward, Unit::Line, "ArrowDown", false),
            "moveWordLeft" => (Toward::Left, Unit::Word, "ArrowLeft", true),
            "moveWordRight" => (Toward::Right, Unit::Word, "ArrowRight", true),
            "moveWordBackward" => (Toward::Backward, Unit::Word, "ArrowLeft", true),
            "moveWordForward" => (Toward::Forward, Unit::Word, "ArrowRight", true),
            "moveToBeginningOfLine" | "moveToLeftEndOfLine" => (Toward::Backward, Unit::LineEdge, "Home", false),
            "moveToEndOfLine" | "moveToRightEndOfLine" => (Toward::Forward, Unit::LineEdge, "End", false),
            "moveToBeginningOfParagraph" | "moveParagraphBackward" => (Toward::Backward, Unit::ParagraphEdge, "ArrowUp", true),
            "moveToEndOfParagraph" | "moveParagraphForward" => (Toward::Forward, Unit::ParagraphEdge, "ArrowDown", true),
            "moveToBeginningOfDocument" => (Toward::Backward, Unit::Document, "Home", true),
            "moveToEndOfDocument" => (Toward::Forward, Unit::Document, "End", true),
            "pageUp" => (Toward::Backward, Unit::Line, "PageUp", false),
            "pageDown" => (Toward::Forward, Unit::Line, "PageDown", false),
            _ => return false,
        };
        self.flush();
        match self.target() {
            Target::Field(f) => self.field_key(f, key, extend, words),
            _ if key.starts_with("Page") => self.move_key(key, extend, false),
            _ => {
                let done = self.modify(extend, toward, unit);
                self.state().undo.close();
                done
            }
        }
    }

    /// Keeps what is deleted to the end of a line, for `yank:`.
    fn kill(&mut self, forward: bool) {
        let Target::Field(f) = self.target() else { return };
        let Some(s) = field::selection(self.doc, f) else { return };
        let text = field::text(self.doc, f);
        let range = if s.anchor != s.focus {
            s.range()
        } else if forward {
            s.focus..text[s.focus..].find('\n').map_or(text.len(), |i| s.focus + i)
        } else {
            text[..s.focus].rfind('\n').map_or(0, |i| i + 1)..s.focus
        };
        let text = text.get(range).unwrap_or_default().to_owned();
        if !text.is_empty() {
            KILLED.with(|k| k.replace(text));
        }
    }

    /// A field got the focus by Tab, with all of its text selected.
    pub(crate) fn focused_by_key(&mut self, node: NodeId) {
        if super::is_field(self.doc, node) {
            self.tell_select(node);
        } else if !self.doc.date_segments(node).is_empty() {
            // The segmented control has an internal selection. Its public
            // selection is a collapsed boundary just before the control.
            if let Some(parent) = self.doc.get_node(node).and_then(|n| n.parent) {
                let at = Place { node: parent, offset: super::index_of(self.doc, node) };
                sel::set(self.doc, at, at);
            }
        } else if super::edit_attribute(self.doc, node) == Some(true) {
            self.caret_into(node);
        }
    }

    /// An editor that gets the focus has a caret: where it was, or at its start.
    pub fn caret_into(&mut self, host: NodeId) {
        if sel::selection(self.doc).is_some_and(|(a, _)| self.doc.is_inside(a.node, host)) {
            return;
        }
        self.flush();
        let flow = sel::flow(self.doc, host);
        if let Some(place) = flow.place(self.doc, 0, false) {
            sel::set(self.doc, place, place);
        }
    }

    // The clipboard.

    /// Where the events of the clipboard go.
    fn clip_target(&self) -> NodeId {
        let field = focused_field(self.doc);
        let page = || {
            let (a, _) = sel::ordered(self.doc)?;
            let mut node = child_or_self(self.doc, a);
            loop {
                let n = self.doc.get_node(node)?;
                if !n.is_element() {
                    return n.parent;
                }
                match n.children.first() {
                    Some(first) => node = *first,
                    None => return Some(node),
                }
            }
        };
        field
            .or_else(page)
            .or_else(|| focused(self.doc))
            .or_else(|| self.doc.find_body_node().map(|b| b.id))
            .unwrap_or_else(|| self.doc.root_node().id)
    }

    fn clip_event(&mut self, name: &'static str, transfer: &Transfer) -> bool {
        let target = self.clip_target();
        self.tell(&UserEvent {
            target,
            name,
            bubbles: true,
            cancelable: true,
            kind: UserKind::Clipboard(transfer),
        })
    }

    /// What is selected, in the formats of the clipboard. Empty without a selection.
    pub fn selected(&mut self) -> Vec<Format> {
        self.flush();
        if let Some(f) = focused_field(self.doc) {
            let range = field::selection(self.doc, f).map(|s| s.range());
            let text = range.and_then(|r| field::text(self.doc, f).get(r)).unwrap_or_default();
            if text.is_empty() || field::kind(self.doc, f) == "password" {
                return Vec::new();
            }
            return vec![Format::new(TEXT, text)];
        }
        let Some((a, b)) = sel::ordered(self.doc).filter(|(a, b)| a != b) else {
            return Vec::new();
        };
        let text = sel::text(self.doc);
        let html = html::between(self.doc, a, b);
        if text.is_empty() && !html.contains("<img") {
            return Vec::new();
        }
        vec![Format::new(TEXT, text.replace('\u{a0}', " ")), Format::new(HTML, html)]
    }

    /// Copies or cuts: the events, and what they leave to do.
    pub fn copy(&mut self, cut: bool) -> bool {
        let transfer = Transfer::default();
        self.clip_event(if cut { "beforecut" } else { "beforecopy" }, &transfer);
        let go = self.clip_event(if cut { "cut" } else { "copy" }, &transfer);
        transfer.set_mode(Mode::Gone);
        if !go {
            // The page has said what is copied, unless that is nothing.
            let formats = transfer.formats();
            if !formats.is_empty() {
                self.give(formats);
            }
            return true;
        }
        let formats = self.selected();
        if formats.is_empty() {
            return false;
        }
        if cut {
            let edit = Edit::new("deleteByCut");
            match self.target() {
                Target::Field(f) if field::writable(self.doc, f) => {
                    self.give(formats);
                    let Some(s) = field::selection(self.doc, f) else { return false };
                    self.edit_field(f, s.range(), "", &edit, Join::No);
                }
                Target::Rich(host) => {
                    self.give(formats);
                    self.edit_rich(host, None, &edit, Join::No, |_, at| at);
                }
                _ => return false,
            }
        } else {
            self.give(formats);
        }
        true
    }

    /// Hands data to the clipboard of the system.
    pub fn give(&mut self, formats: Vec<Format>) {
        self.state().outbox = Some(formats);
    }

    /// Asks for the clipboard; the answer is [`Self::paste`].
    pub fn ask_paste(&mut self, plain: bool) -> bool {
        self.state().paste_asked = Some(plain);
        true
    }

    /// Pastes what is on the clipboard.
    pub fn paste(&mut self, formats: Vec<Format>, plain: bool) -> bool {
        let mut formats = formats;
        if plain {
            formats.retain(|f| f.name == TEXT);
        }
        let transfer = Transfer::from_formats(formats, Mode::ReadOnly);
        let go = self.clip_event("paste", &transfer);
        if !go {
            transfer.set_mode(Mode::Gone);
            return true;
        }
        let done = self.enter_transfer(&transfer, "insertFromPaste", plain, None);
        transfer.set_mode(Mode::Gone);
        done
    }

    /// Puts data at the caret, from the clipboard or a drop.
    pub(crate) fn enter_transfer(&mut self, transfer: &Transfer, input_type: &'static str, bare: bool, field_at: Option<(usize, Join)>) -> bool {
        let text = transfer.text(TEXT);
        let text = if text.is_empty() { transfer.text(super::transfer::URIS) } else { text };
        match self.target() {
            Target::Field(f) => {
                if text.is_empty() {
                    // A picture or a file: told, though a field takes nothing of it.
                    let edit = Edit::new(input_type);
                    if !field::writable(self.doc, f) || !self.before_input(f, &edit) {
                        return false;
                    }
                    self.input(f, &edit);
                    return true;
                }
                // The end of a list of lines is no line.
                let edit = Edit::text(input_type, &text);
                // Keep the pre-drop selection for undo. The insertion
                // range is the drop point, independent of the caret.
                if let Some((at, join)) = field_at {
                    self.edit_field(f, at..at, &text, &edit, join)
                } else {
                    self.insert_in_field(f, &text, &edit, false)
                }
            }
            Target::Rich(host) => {
                let plain = plain_only(self.doc, host);
                let html = if plain { String::new() } else { transfer.text(HTML) };
                let html = if html.is_empty() && text.is_empty() && !plain { pictures(transfer) } else { html };
                if html.is_empty() && text.is_empty() {
                    return false;
                }
                let edit = Edit {
                    transfer: Some(transfer),
                    inner: true,
                    plain: bare,
                    ..Edit::new(input_type)
                };
                self.edit_rich(host, None, &edit, Join::No, |rich, at| {
                    if html.is_empty() {
                        insert_lines(rich, at, &text, plain)
                    } else {
                        insert_html(rich, at, html::selected_part(&html))
                    }
                })
            }
            Target::None => false,
        }
    }

    // Commands of scripts and menus.

    pub fn supported(name: &str) -> bool {
        COMMANDS.contains(&name.to_lowercase().as_str())
    }

    /// `queryCommandEnabled`, which tells the page that somebody wants to copy.
    pub fn asked_enabled(&mut self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.flush();
        if matches!(name.as_str(), "copy" | "cut") {
            let transfer = Transfer::default();
            if !self.clip_event(if name == "cut" { "beforecut" } else { "beforecopy" }, &transfer) {
                return true;
            }
        }
        self.enabled(&name)
    }

    /// What is typed next can be undone on its own.
    pub fn close_typing(&mut self) {
        if super::state(self.doc).is_some() {
            self.state().undo.close();
        }
    }

    pub fn enabled(&mut self, name: &str) -> bool {
        let target = self.target();
        match name.to_lowercase().as_str() {
            "undo" => self.can_undo(),
            "redo" => self.can_redo(),
            "copy" => !self.selected().is_empty(),
            "cut" => target != Target::None && !self.selected().is_empty(),
            "paste" => false,
            "selectall" | "stylewithcss" | "defaultparagraphseparator" => true,
            "unselect" => sel::selection(self.doc).is_some(),
            name if !Self::supported(name) => false,
            "delete" | "forwarddelete" | "inserttext" | "insertlinebreak" | "insertparagraph" | "inserthtml" => match target {
                Target::Field(f) => field::writable(self.doc, f),
                target => target != Target::None,
            },
            _ => matches!(target, Target::Rich(h) if !plain_only(self.doc, h)),
        }
    }

    /// `queryCommandState`.
    pub fn is_on(&mut self, name: &str) -> bool {
        let name = name.to_lowercase();
        let Target::Rich(host) = self.target() else {
            return false;
        };
        if let Some(style) = style_named(&name) {
            if let Some((_, on)) = self.state().style.iter().find(|(n, _)| *n == style.0) {
                return *on;
            }
            let texts = self.selected_texts(host);
            if texts.is_empty() {
                let at = sel::selection(self.doc).map(|(a, _)| a.node);
                return at.is_some_and(|n| styled_by(self.doc, n, style).is_some());
            }
            return texts.iter().all(|t| styled_by(self.doc, t.0, style).is_some());
        }
        let list = match name.as_str() {
            "insertorderedlist" => "ol",
            "insertunorderedlist" => "ul",
            _ => return false,
        };
        self.selected_blocks(host).iter().all(|b| {
            let up = self.doc.get_node(*b).and_then(|n| n.parent);
            tag(self.doc, *b) == "li" && up.is_some_and(|u| tag(self.doc, u) == list)
        })
    }

    /// `queryCommandValue`.
    pub fn value_of(&mut self, name: &str) -> String {
        let name = name.to_lowercase();
        if name == "formatblock"
            && let Target::Rich(host) = self.target()
            && let Some((a, _)) = sel::selection(self.doc)
        {
            let block = block_of(self.doc, a.node, host);
            let t = tag(self.doc, block);
            return if block == host || t == "div" { String::new() } else { t.to_owned() };
        }
        if style_named(&name).is_some() || name.starts_with("insert") {
            return self.is_on(&name).to_string();
        }
        String::new()
    }

    /// `execCommand`.
    pub fn exec(&mut self, name: &str, value: &str) -> bool {
        let before = std::mem::replace(&mut self.quiet, true);
        let (at, name) = (sel::selection(self.doc), name.to_lowercase());
        let done = self.exec_quietly(&name, value);
        // A command of a script that moved the selection is told, unlike its other
        // changes. An insertion moves it even where it stays in the same text.
        if sel::selection(self.doc) != at || done && name.starts_with("insert") {
            self.state().moved = true;
        }
        self.quiet = before;
        done
    }

    fn exec_quietly(&mut self, name: &str, value: &str) -> bool {
        self.flush();
        if !self.enabled(name) {
            // A page may copy without a selection, by the event.
            return matches!(name, "copy" | "cut") && self.copy(name == "cut");
        }
        match name {
            "undo" => {
                self.undo();
                true
            }
            "redo" => {
                self.redo();
                true
            }
            "copy" => self.copy(false),
            "cut" => self.copy(true),
            "selectall" => self.select_all(),
            "unselect" => {
                sel::clear(self.doc);
                true
            }
            "delete" => self.delete(false, Over::Character),
            "forwarddelete" => self.delete(true, Over::Character),
            "inserttext" => self.put_text(value, "insertText", None, false),
            "insertlinebreak" | "insertparagraph" => match self.target() {
                Target::Rich(host) => {
                    self.break_line(host, name == "insertlinebreak");
                    true
                }
                Target::Field(f) => {
                    let edit = Edit::new("insertLineBreak");
                    self.insert_in_field(f, "\n", &edit, false)
                }
                Target::None => false,
            },
            "inserthtml" => match self.target() {
                Target::Rich(host) => {
                    let edit = Edit::new("");
                    self.edit_rich_quietly(host, &edit, |rich, at| {
                        let behind = outside(rich, at);
                        rich.exact = behind != at;
                        let at = behind;
                        insert_html(rich, at, value)
                    });
                    true
                }
                _ => self.put_text(value, "insertText", None, false),
            },
            "stylewithcss" | "defaultparagraphseparator" => true,
            _ => match self.target() {
                Target::Rich(host) => self.format(host, name, value),
                _ => false,
            },
        }
    }

    /// An edit by a script, which knows what it does: no `beforeinput`.
    fn edit_rich_quietly(&mut self, host: NodeId, edit: &Edit<'_>, change: impl FnOnce(&mut Rich<'_, '_>, Place) -> Place) {
        self.flush();
        let Some((from, to)) = sel::ordered(self.doc) else { return };
        let before = snap(self.doc);
        let mut rich = Rich::new(self, host);
        let at = if from == to { from } else { rich.delete(from, to) };
        let caret = change(&mut rich, at);
        rich.done(Some(caret), before, Some(edit), Join::No);
    }

    fn format(&mut self, host: NodeId, name: &str, value: &str) -> bool {
        if let Some(style) = style_named(name) {
            return self.toggle_style(host, style);
        }
        match name {
            "createlink" => {
                if value.is_empty() {
                    return false;
                }
                self.on_texts(host, Edit::text("insertLink", value), |rich, texts| {
                    for (text, _, _) in &texts {
                        if let Some(old) = ancestor(rich.doc(), *text, "a") {
                            isolate(rich, *text, old);
                            if let Some(a) = rich.parent_of(*text) {
                                rich.attribute(a, "href", Some(value));
                            }
                            continue;
                        }
                        let a = rich.element("a");
                        rich.attribute(a, "href", Some(value));
                        wrap(rich, *text, a);
                    }
                    join_same(rich, &texts);
                })
            }
            "unlink" => {
                let caret = sel::selection(self.doc).filter(|(a, f)| a == f).map(|(a, _)| a.node);
                if let Some(link) = caret.and_then(|n| ancestor(self.doc, n, "a")) {
                    return self.restructure(host, "", |rich| rich.unwrap(link));
                }
                self.on_texts(host, Edit::new(""), |rich, texts| {
                    for (text, _, _) in &texts {
                        if let Some(a) = ancestor(rich.doc(), *text, "a") {
                            let a = isolate(rich, *text, a);
                            rich.unwrap(a);
                        }
                    }
                    join_texts(rich, &texts);
                })
            }
            "removeformat" => self.on_texts(host, Edit::new("formatRemove"), |rich, texts| {
                for (text, _, _) in &texts {
                    while let Some(el) = formatting(rich.doc(), *text) {
                        let el = isolate(rich, *text, el);
                        // Removing an inherited style leaves the cleared inline style
                        // declaration on surviving formatting elements.
                        for child in rich.kids(el) {
                            if matches!(tag(rich.doc(), child), "b" | "i" | "u" | "s")
                                && crate::dom::attribute(rich.doc(), child, "style").is_none()
                            {
                                rich.attribute(child, "style", Some(""));
                            }
                        }
                        rich.unwrap(el);
                    }
                }
            }),
            "formatblock" => {
                let name = value.trim_matches(['<', '>', ' ']).to_lowercase();
                let known = matches!(
                    name.as_str(),
                    "address" | "article" | "aside" | "blockquote" | "div" | "footer" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                        | "header" | "main" | "nav" | "p" | "pre" | "section"
                );
                if !known {
                    return false;
                }
                let blocks = self.lines(host);
                self.restructure(host, "", |rich| {
                    for block in blocks {
                        let block = own_block(rich, block);
                        if tag(rich.doc(), block) != name && tag(rich.doc(), block) != "li" {
                            rename(rich, block, &name);
                        }
                    }
                })
            }
            "insertorderedlist" | "insertunorderedlist" => {
                let list = if name == "insertorderedlist" { "ol" } else { "ul" };
                let blocks = self.lines(host);
                let type_ = if list == "ol" { "insertOrderedList" } else { "insertUnorderedList" };
                self.restructure(host, type_, |rich| toggle_list(rich, blocks, list))
            }
            "indent" => {
                let blocks = self.lines(host);
                self.restructure(host, "formatIndent", |rich| {
                    let quote = rich.element("blockquote");
                    rich.attribute(quote, "style", Some("margin: 0 0 0 40px; border: none; padding: 0px;"));
                    let mut first = true;
                    for block in blocks {
                        let block = own_block(rich, block);
                        if first {
                            let up = rich.parent_of(block).unwrap_or(rich.host);
                            rich.insert(quote, up, Some(block));
                            first = false;
                        }
                        rich.insert(block, quote, None);
                    }
                })
            }
            "outdent" => {
                let blocks = self.lines(host);
                self.restructure(host, "formatOutdent", |rich| {
                    for block in blocks {
                        let quote = block.line().and_then(|n| ancestor(rich.doc(), n, "blockquote"));
                        if let Some(quote) = quote {
                            rich.unwrap(quote);
                        }
                    }
                })
            }
            "inserthorizontalrule" => {
                let edit = Edit::new("insertHorizontalRule");
                self.edit_rich_quietly(host, &edit, |rich, at| insert_html(rich, at, "<hr>"));
                true
            }
            "insertimage" => {
                let mut src = String::new();
                for c in value.chars() {
                    match c {
                        '"' => src.push_str("&quot;"),
                        '&' => src.push_str("&amp;"),
                        c => src.push(c),
                    }
                }
                let edit = Edit::new("");
                self.edit_rich_quietly(host, &edit, |rich, at| insert_html(rich, at, &format!("<img src=\"{src}\">")));
                true
            }
            "forecolor" | "backcolor" => {
                let property = if name == "forecolor" { "color" } else { "background-color" };
                self.on_texts(host, Edit::new(""), |rich, texts| {
                    for (text, _, _) in &texts {
                        let span = rich.element("span");
                        rich.attribute(span, "style", Some(&format!("{property}: {value};")));
                        wrap(rich, *text, span);
                    }
                })
            }
            _ => false,
        }
    }

    /// Whole parts of texts that are selected, with where they start and end in them.
    fn selected_texts(&mut self, host: NodeId) -> Vec<(NodeId, usize, usize)> {
        let Some((flow, a, f)) = sel::positions(self.doc) else {
            return Vec::new();
        };
        let mut out: Vec<(NodeId, usize, usize)> = Vec::new();
        for c in &flow.chars[a.min(f)..a.max(f)] {
            if c.kind != Kind::Text || !self.doc.is_inside(c.node, host) {
                continue;
            }
            let end = c.offset as usize + usize::from(c.units);
            match out.last_mut() {
                Some((n, _, to)) if *n == c.node => *to = end,
                _ => out.push((c.node, c.offset as usize, end)),
            }
        }
        out
    }

    fn selected_blocks(&mut self, host: NodeId) -> Vec<NodeId> {
        self.lines(host).into_iter().filter_map(|l| l.block).collect()
    }

    /// The lines that are selected, each with its block.
    fn lines(&mut self, host: NodeId) -> Vec<Line> {
        self.flush();
        let Some((flow, a, f)) = sel::positions(self.doc) else {
            return Vec::new();
        };
        let (from, to) = (a.min(f), a.max(f));
        let mut out: Vec<Line> = Vec::new();
        let mut at = from;
        loop {
            let (start, end) = flow.block(at);
            if let Some(place) = flow.place(self.doc, start, false) {
                let first = child_or_self(self.doc, place);
                let block = block_of(self.doc, first, host);
                let block = (block != host).then_some(block);
                if !out.iter().any(|l| l.block.is_some() && l.block == block) {
                    out.push(Line { block, first });
                }
            }
            at = end + 1;
            if at > to || at >= flow.len() {
                return out;
            }
        }
    }

    /// Changes elements around what is selected, which stays selected.
    fn restructure(&mut self, host: NodeId, input_type: &'static str, change: impl FnOnce(&mut Rich<'_, '_>)) -> bool {
        let before = snap(self.doc);
        let mut rich = Rich::new(self, host);
        change(&mut rich);
        rich.ed.state().moved = true;
        let edit = Edit::new(input_type);
        rich.done(None, before, Some(&edit), Join::No)
    }

    /// Changes the look of the selected texts, each cut to what is selected of it.
    fn on_texts(&mut self, host: NodeId, edit: Edit<'_>, change: impl FnOnce(&mut Rich<'_, '_>, Vec<(NodeId, usize, usize)>)) -> bool {
        let texts = self.selected_texts(host);
        if texts.is_empty() {
            return true;
        }
        let forward = sel::selection(self.doc).is_some_and(|(a, f)| sel::compare(self.doc, a, f) != std::cmp::Ordering::Greater);
        let before = snap(self.doc);
        let mut rich = Rich::new(self, host);
        let mut whole = Vec::new();
        for (node, from, to) in texts {
            let len = length(rich.doc(), node);
            let node = if to < len {
                rich.split_after(Place { node, offset: to }, rich.next_of(node));
                node
            } else {
                node
            };
            let node = if from > 0 {
                rich.split_after(Place { node, offset: from }, rich.next_of(node))
            } else {
                node
            };
            whole.push((node, 0, to - from));
        }
        let original = sel::selection(rich.ed.doc);
        let (first, last) = (whole[0].0, whole[whole.len() - 1].0);
        let end = length(rich.doc(), last);
        let (a, b) = (Place { node: first, offset: 0 }, Place { node: last, offset: end });
        sel::set(rich.ed.doc, a, b);
        change(&mut rich, whole);
        if !forward && let Some((a, b)) = sel::selection(rich.ed.doc) {
            sel::set(rich.ed.doc, b, a);
        }
        if original != sel::selection(rich.ed.doc) || edit.input_type != "formatRemove" {
            rich.ed.state().moved = true;
        }
        rich.done(None, before, Some(&edit), Join::No)
    }

    fn toggle_style(&mut self, host: NodeId, style: Style) -> bool {
        self.flush();
        let on = !self.is_on(style.0);
        let edit = Edit::new(style.3);
        if !self.before_input(host, &edit) {
            return true;
        }
        if self.selected_texts(host).is_empty() {
            let pending = &mut self.state().style;
            pending.retain(|(n, _)| *n != style.0);
            pending.push((style.0, on));
            return true;
        }
        self.on_texts(host, edit, |rich, texts| {
            for (text, _, _) in &texts {
                let now = styled_by(rich.doc(), *text, style);
                match (now, on) {
                    (None, true) => {
                        let el = rich.element(style.1);
                        wrap(rich, *text, el);
                    }
                    (Some(el), false) => {
                        let el = isolate(rich, *text, el);
                        // Removing an inherited style leaves the cleared inline style
                        // declaration on surviving formatting elements.
                        for child in rich.kids(el) {
                            if matches!(tag(rich.doc(), child), "b" | "i" | "u" | "s")
                                && crate::dom::attribute(rich.doc(), child, "style").is_none()
                            {
                                rich.attribute(child, "style", Some(""));
                            }
                        }
                        rich.unwrap(el);
                    }
                    _ => {}
                }
            }
            join_same(rich, &texts);
        })
    }
}

/// A line that is selected.
#[derive(Clone, Copy, Debug)]
struct Line {
    /// `None` when it is directly in the editor.
    block: Option<NodeId>,
    first: NodeId,
}

impl Line {
    fn line(self) -> Option<NodeId> {
        self.block.or(Some(self.first))
    }
}

fn index_of_element(doc: &BaseDocument, node: NodeId) -> usize {
    let Some(up) = doc.get_node(node).and_then(|n| doc.get_node(n.parent?)) else {
        return 0;
    };
    let elements = up.children.iter().filter(|c| doc.get_node(**c).is_some_and(|n| n.is_element()));
    elements.take_while(|c| **c != node).count()
}

fn child_or_self(doc: &BaseDocument, place: Place) -> NodeId {
    let kid = doc.get_node(place.node).filter(|n| n.is_element()).and_then(|n| n.children.get(place.offset).copied());
    kid.unwrap_or(place.node)
}

fn ancestor(doc: &BaseDocument, node: NodeId, name: &str) -> Option<NodeId> {
    let mut at = Some(node);
    while let Some(id) = at {
        if tag(doc, id) == name {
            return Some(id);
        }
        if edit_attribute(doc, id).is_some() {
            return None;
        }
        at = doc.get_node(id).and_then(|n| n.parent);
    }
    None
}

/// The nearest element that only gives a look.
fn formatting(doc: &BaseDocument, node: NodeId) -> Option<NodeId> {
    let mut at = doc.get_node(node)?.parent;
    while let Some(id) = at {
        if edit_attribute(doc, id).is_some() || is_block(doc, id) {
            return None;
        }
        if matches!(
            tag(doc, id),
            "b" | "strong" | "i" | "em" | "u" | "ins" | "s" | "strike" | "del" | "sub" | "sup" | "span" | "font" | "code" | "mark"
                | "small" | "big" | "tt" | "kbd" | "samp" | "var" | "q" | "cite" | "dfn" | "abbr"
        ) {
            return Some(id);
        }
        at = doc.get_node(id)?.parent;
    }
    None
}

/// Puts an element around a node.
fn wrap(rich: &mut Rich<'_, '_>, node: NodeId, el: NodeId) {
    let up = rich.parent_of(node).unwrap_or(rich.host);
    rich.insert(el, up, Some(node));
    rich.insert(node, el, None);
}

/// Cuts an element so that only the way to a node in it is left. The result is that part.
fn isolate(rich: &mut Rich<'_, '_>, node: NodeId, el: NodeId) -> NodeId {
    let Some(up) = rich.parent_of(el) else { return el };
    let after = Place {
        node: rich.parent_of(node).unwrap_or(up),
        offset: index_of(rich.doc(), node) + 1,
    };
    rich.split_to(after, up);
    let before = rich.front(node);
    rich.split_to(before, up);
    let mut at = node;
    while let Some(parent) = rich.parent_of(at) {
        if parent == up {
            return at;
        }
        at = parent;
    }
    el
}

fn same_look(doc: &BaseDocument, a: NodeId, b: NodeId) -> bool {
    let of = |n: NodeId| doc.get_node(n).and_then(|n| n.element_data());
    match (of(a), of(b)) {
        (Some(a), Some(b)) => {
            let list = |e: &blitz_dom::ElementData| e.attrs().iter().map(|a| (a.name.local.clone(), a.value.to_string())).collect::<Vec<_>>();
            a.name == b.name && list(a) == list(b)
        }
        _ => false,
    }
}

/// Joins neighbours with the same look.
fn join_same(rich: &mut Rich<'_, '_>, texts: &[(NodeId, usize, usize)]) {
    for (text, _, _) in texts {
        let mut el = *text;
        while let Some(up) = rich.parent_of(el) {
            if up == rich.host || is_block(rich.doc(), up) {
                break;
            }
            el = up;
            if let Some(before) = rich.previous_of(el)
                && same_look(rich.doc(), before, el)
            {
                let first = rich.kids(el).first().copied();
                for kid in rich.kids(before) {
                    rich.insert(kid, el, first);
                }
                rich.remove(before);
            }
            if let Some(after) = rich.next_of(el)
                && same_look(rich.doc(), after, el)
            {
                for kid in rich.kids(after) {
                    rich.insert(kid, el, None);
                }
                rich.remove(after);
            }
        }
    }
}

/// Joins texts that were cut and stand next to each other again.
fn join_texts(rich: &mut Rich<'_, '_>, texts: &[(NodeId, usize, usize)]) {
    for (text, _, _) in texts {
        if rich.parent_of(*text).is_none() {
            continue;
        }
        while let Some(before) = rich.previous_of(*text).filter(|n| crate::dom::is_text(rich.doc(), *n)) {
            rich.merge_texts(before, *text, false);
        }
        while let Some(after) = rich.next_of(*text).filter(|n| crate::dom::is_text(rich.doc(), *n)) {
            rich.merge_texts(after, *text, true);
        }
    }
}

/// The block of a line; one is made for a line directly in the editor.
fn own_block(rich: &mut Rich<'_, '_>, line: Line) -> NodeId {
    if let Some(block) = line.block.filter(|b| !matches!(tag(rich.doc(), *b), "td" | "th")) {
        return block;
    }
    // From the first node of the line to its end.
    let mut first = line.first;
    let top = line.block.unwrap_or(rich.host);
    while let Some(up) = rich.parent_of(first).filter(|up| *up != top) {
        first = up;
    }
    while let Some(before) = rich.previous_of(first) {
        if is_block(rich.doc(), before) || tag(rich.doc(), before) == "br" {
            break;
        }
        first = before;
    }
    let div = rich.element("div");
    rich.insert(div, top, Some(first));
    let mut next = Some(first);
    while let Some(node) = next {
        if is_block(rich.doc(), node) {
            break;
        }
        next = rich.next_of(node);
        let last = tag(rich.doc(), node) == "br";
        rich.insert(node, div, None);
        if last {
            break;
        }
    }
    div
}

/// Puts what is in a block into another kind of block.
fn rename(rich: &mut Rich<'_, '_>, block: NodeId, name: &str) -> NodeId {
    let new = rich.element(name);
    let up = rich.parent_of(block).unwrap_or(rich.host);
    rich.insert(new, up, Some(block));
    for kid in rich.kids(block) {
        rich.insert(kid, new, None);
    }
    rich.remove(block);
    new
}

fn toggle_list(rich: &mut Rich<'_, '_>, lines: Vec<Line>, list: &str) {
    let blocks: Vec<NodeId> = lines.into_iter().map(|l| own_block(rich, l)).collect();
    let list_of = |rich: &Rich<'_, '_>, b: NodeId| {
        let up = rich.parent_of(b)?;
        (tag(rich.doc(), b) == "li" && matches!(tag(rich.doc(), up), "ul" | "ol")).then_some(up)
    };
    let lists: Vec<Option<NodeId>> = blocks.iter().map(|b| list_of(rich, *b)).collect();
    // List commands over adjacent paragraphs retain the first paragraph as
    // the editing container, including its attributes and live references.
    if let Some(&first) = blocks.first()
        && blocks.iter().all(|&b| tag(rich.doc(), b) == "p")
        && blocks.windows(2).all(|pair| rich.next_of(pair[0]) == Some(pair[1]))
    {
        let container = rich.element(list);
        for &block in &blocks {
            let item = rich.element("li");
            rich.insert(item, container, None);
            for child in rich.kids(block) {
                rich.insert(child, item, None);
            }
            if block != first {
                rich.remove(block);
            }
        }
        rich.insert(container, first, None);
        return;
    }
    // Keep paragraph-local items in order when changing list type or
    // turning the list back into lines separated by breaks.
    if let Some(&Some(old)) = lists.first()
        && let Some(parent) = rich.parent_of(old)
        && tag(rich.doc(), parent) == "p"
        && lists.iter().all(|l| l.is_some_and(|id| rich.parent_of(id) == Some(parent)
            && rich.kids(id).iter().all(|b| blocks.contains(b))
            && tag(rich.doc(), id) == tag(rich.doc(), old)))
    {
        let off = tag(rich.doc(), old) == list;
        for (i, (&block, source)) in blocks.iter().zip(&lists).enumerate() {
            if off {
                if i > 0 {
                    let br = rich.element("br");
                    rich.insert(br, parent, *source);
                }
                for child in rich.kids(block) {
                    rich.insert(child, parent, *source);
                }
                rich.remove(block);
            } else {
                let new = rich.element(list);
                rich.insert(new, parent, *source);
                rich.insert(block, new, None);
            }
            if let Some(id) = source && rich.kids(*id).is_empty() {
                rich.remove(*id);
            }
        }
        return;
    }
    if !lists.is_empty() && lists.iter().all(|l| l.is_some_and(|l| tag(rich.doc(), l) == list)) {
        // Off: the items become lines again.
        for block in blocks {
            rich.keep_places(|rich| rich.leave_list(block));
        }
        return;
    }
    let mut done = Vec::new();
    for block in &blocks {
        if let Some(old) = list_of(rich, *block) {
            if tag(rich.doc(), old) != list && !done.contains(&old) {
                done.push(rename(rich, old, list));
            }
        }
    }
    let plain: Vec<NodeId> = blocks.into_iter().filter(|b| list_of(rich, *b).is_none()).collect();
    let Some(first) = plain.first() else { return };
    let new = rich.element(list);
    let up = rich.parent_of(*first).unwrap_or(rich.host);
    rich.insert(new, up, Some(*first));
    for block in plain {
        let item = rich.element("li");
        rich.insert(item, new, None);
        for kid in rich.kids(block) {
            rich.insert(kid, item, None);
        }
        rich.remove(block);
    }
}

/// The styles that were chosen for what is typed next.
fn apply_pending(rich: &mut Rich<'_, '_>, at: Place, pending: &[(&'static str, bool)]) -> Place {
    let mut at = at;
    for (name, on) in pending {
        let Some(style) = style_named(name) else { continue };
        let now = styled_by(rich.doc(), at.node, style);
        match (now, on) {
            (None, true) => {
                let (up, next) = rich.split_text(at);
                let el = rich.element(style.1);
                rich.insert(el, up, next);
                at = Place { node: el, offset: 0 };
            }
            (Some(el), false) => {
                let Some(up) = rich.parent_of(el) else { continue };
                let next = rich.split_to(at, up);
                let text = rich.text_node("");
                rich.insert(text, up, next);
                at = Place { node: text, offset: 0 };
            }
            _ => {}
        }
    }
    at
}

/// At the end of an element that gives a look: behind it, so that what a script puts
/// there has its own.
fn outside(rich: &Rich<'_, '_>, at: Place) -> Place {
    let mut at = at;
    while let Some(el) = formatting(rich.doc(), at.node).or_else(|| {
        let own = !crate::dom::is_text(rich.doc(), at.node) && !is_block(rich.doc(), at.node) && at.node != rich.host;
        own.then_some(at.node)
    }) {
        let end = rich.last_text(el).map(|t| Place { node: t, offset: length(rich.doc(), t) });
        if end != Some(at) {
            break;
        }
        at = rich.front(el);
        at.offset += 1;
        if rich.parent_of(el) == Some(rich.host) || rich.parent_of(el).is_some_and(|up| is_block(rich.doc(), up)) {
            break;
        }
    }
    at
}

/// Text whose lines become paragraphs, or breaks where only plain text goes.
fn insert_lines(rich: &mut Rich<'_, '_>, at: Place, text: &str, plain: bool) -> Place {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut at = at;
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            at = if plain || rich.keeps_space(at.node) { rich.insert_break(at) } else { rich.split_paragraph(at) };
        }
        if !line.is_empty() {
            at = rich.insert_text(at, line);
        }
    }
    at
}

/// The images of a transfer as HTML.
fn pictures(transfer: &Transfer) -> String {
    let data = transfer.get();
    let mut out = String::new();
    for item in &data.items {
        if let Item::File(f) = item
            && f.mime.starts_with("image/")
            && let Ok(bytes) = f.read()
        {
            out.push_str(&format!("<img src=\"data:{};base64,{}\">", f.mime, base64(&bytes)));
        }
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let n = u32::from(part[0]) << 16 | u32::from(*part.get(1).unwrap_or(&0)) << 8 | u32::from(*part.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= part.len() {
                out.push(SET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Puts HTML at a place: words into the line, blocks between the halves of the paragraph.
pub(crate) fn insert_html(rich: &mut Rich<'_, '_>, at: Place, html: &str) -> Place {
    let fragment = crate::parse::fragment(rich.ed.doc, Some(rich.host), html);
    html::clean(rich.ed.doc, fragment);
    let kids = rich.kids(fragment);
    // White space between blocks is no line.
    let blank = |rich: &Rich<'_, '_>, k: NodeId| {
        let n = rich.doc().get_node(k);
        n.and_then(|n| n.text_data()).is_some_and(|t| t.content.trim_matches([' ', '\n', '\t', '\r']).is_empty())
    };
    let blocks = kids.iter().any(|k| is_block(rich.doc(), *k));
    let kids: Vec<NodeId> = kids.into_iter().filter(|k| !(blocks && blank(rich, *k))).collect();
    if kids.is_empty() {
        return at;
    }
    let caret = if blocks { insert_blocks(rich, at, kids) } else { insert_inline(rich, at, kids) };
    rich.ed.doc.mutate().remove_and_drop_node(fragment);
    caret
}

fn end_of(rich: &Rich<'_, '_>, node: NodeId) -> Place {
    if let Some(t) = rich.last_text(node)
        && rich.kids(node).last().is_none_or(|k| rich.last_text(*k) == Some(t))
    {
        return Place {
            node: t,
            offset: length(rich.doc(), t),
        };
    }
    if rich.kids(node).is_empty() || flow::is_object(rich.doc(), node) {
        let mut place = rich.front(node);
        place.offset += 1;
        return place;
    }
    Place {
        node,
        offset: length(rich.doc(), node),
    }
}

fn insert_inline(rich: &mut Rich<'_, '_>, at: Place, kids: Vec<NodeId>) -> Place {
    // Only text goes into the text that is there.
    if let [only] = kids[..]
        && crate::dom::is_text(rich.doc(), only)
    {
        let text = rich.doc().get_node(only).and_then(|n| n.text_data()).map(|t| t.content.clone());
        return rich.insert_text(at, &text.unwrap_or_default());
    }
    let block = block_of(rich.doc(), at.node, rich.host);
    let filler = rich.kids(block).first().copied().filter(|k| rich.kids(block).len() == 1 && tag(rich.doc(), *k) == "br");
    let (up, next) = rich.split_text(at);
    let (mut first, mut last) = (None, None);
    for kid in kids {
        rich.insert(kid, up, next);
        first = first.or(Some(kid));
        last = Some(kid);
    }
    if let Some(br) = filler {
        rich.remove(br);
    }
    let Some((first, last)) = first.zip(last) else { return at };
    // A space after an element would go with it when that is taken away.
    if !crate::dom::is_text(rich.doc(), last)
        && let Some(t) = rich.next_of(last).filter(|n| crate::dom::is_text(rich.doc(), *n))
        && rich.doc().get_node(t).and_then(|n| n.text_data()).is_some_and(|d| d.content.starts_with(' '))
        && !rich.keeps_space(t)
    {
        rich.text(t, 0, 1, "\u{a0}");
    }
    let caret = end_of(rich, last);
    let mark = rich.mark(caret);
    if crate::dom::is_text(rich.doc(), last)
        && let Some(t) = rich.next_of(last).filter(|n| crate::dom::is_text(rich.doc(), *n))
    {
        rich.merge_texts(t, last, true);
    }
    if crate::dom::is_text(rich.doc(), first)
        && let Some(t) = rich.previous_of(first).filter(|n| crate::dom::is_text(rich.doc(), *n))
    {
        rich.merge_texts(first, t, true);
    }
    rich.unmark(mark)
}

fn insert_blocks(rich: &mut Rich<'_, '_>, at: Place, kids: Vec<NodeId>) -> Place {
    let block = block_of(rich.doc(), at.node, rich.host);
    let single = kids.len() == 1 && matches!(tag(rich.doc(), kids[0]), "p" | "div") && !rich.kids(kids[0]).iter().any(|k| is_block(rich.doc(), *k));
    if single {
        let inner = rich.kids(kids[0]);
        return insert_inline(rich, at, inner);
    }
    let up = if block == rich.host { block } else { rich.parent_of(block).unwrap_or(rich.host) };
    let empty = block != rich.host && rich::is_empty(rich.doc(), block) || rich.kids(block).iter().all(|k| tag(rich.doc(), *k) == "br");
    let next = if empty && block != rich.host { rich.next_of(block) } else { rich.split_to(at, up) };
    if block == rich.host && empty {
        for kid in rich.kids(block) {
            rich.remove(kid);
        }
    }
    let mut kids = std::collections::VecDeque::from(kids);
    // The first line goes on with the paragraph it comes into.
    if !empty
        && let Some(first) = kids.front().copied().filter(|k| matches!(tag(rich.doc(), *k), "p" | "div"))
        && block != rich.host
        && rich.parent_of(block).is_some()
        && next != Some(block)
    {
        kids.pop_front();
        for kid in rich.kids(first) {
            rich.insert(kid, block, None);
        }
    }
    let mut last = None;
    for kid in kids {
        rich.insert(kid, up, next.filter(|n| rich.parent_of(*n) == Some(up)));
        last = Some(kid);
    }
    if empty && block != rich.host {
        rich.remove(block);
    }
    let caret = last.map(|l| end_of(rich, l));
    // And the last one with the rest of it.
    if let (Some(last), Some(rest)) = (last, next)
        && !empty
        && matches!(tag(rich.doc(), last), "p" | "div")
        && tag(rich.doc(), rest) == tag(rich.doc(), block)
        && rest != block
    {
        for kid in rich.kids(rest) {
            rich.insert(kid, last, None);
        }
        rich.remove(rest);
    }
    caret.unwrap_or_else(|| end_of(rich, block))
}
