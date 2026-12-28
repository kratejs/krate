//! What a screen reader is told of a window: its menu bar, its pages, and the
//! menus and dialogs that are open over it.
//!
//! `krate_doc::ax` knows what is in a document. This module puts the trees of the
//! documents of a window together into one of AccessKit, tells the window what
//! changed in them, and brings what an assistive technology asks for to the
//! document it is about.
//!
//! None of it exists before the window says that somebody listens.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use accesskit::{
    Action as Kit, ActionData, ActionRequest, Affine, AriaCurrent, AutoComplete, HasPopup, Invalid,
    Live, Node, NodeId, Orientation, Point, Rect, Role, SortDirection, TextDirection, TextPosition,
    TextSelection, Toggled, TreeId, TreeInfo, TreeUpdate, Uuid,
};
use krate_doc::ax::{self, Action, Extent, Id, Scroll, Target, Text, Tree};
use krate_doc::{Doc, NodeId as Dom};
use krate_native_platform::ViewRef;

use crate::input::Win;
use crate::window::Access;
use crate::{dialog, popup};

/// The least time between two looks at the documents.
const PAUSE: Duration = Duration::from_millis(40);
/// The same for the places of everything in them, which nobody waits for.
const PLACES: Duration = Duration::from_millis(200);
/// AccessKit counts the characters of a run in a byte.
const RUN: usize = 200;

const WINDOW: NodeId = NodeId(1);

/// Which document of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Bar,
    View(ViewRef),
    /// The menu or list on the surface with this number.
    Menu(u64),
    Dialog(u64),
}

/// A document that is a part of a window, for one look at it.
pub struct Shown<'a> {
    pub doc: &'a mut Doc,
    /// Another number is another document.
    pub document: u64,
    /// What has the focus, when the document does not know.
    pub focus: Option<Dom>,
    /// Its corner in the window, in pixels of the device, and how many of them one
    /// of its own is.
    pub at: (f64, f64),
    pub scale: f64,
}

/// One document as AccessKit knows it.
struct Voice {
    /// It is a page. The document of a menu or a dialog is only how it is drawn.
    page: bool,
    document: u64,
    tree: Tree,
    id: TreeId,
    /// The node of the window that stands for it.
    graft: NodeId,
    graft_node: Node,
    /// The runs of the texts: who they are of, and the first byte of each.
    runs: HashMap<NodeId, (Id, usize)>,
    /// The first number of the runs of a text.
    numbers: HashMap<Id, u64>,
    /// Those that name others, and how they were told: whether the others are
    /// there can change without them.
    related: HashMap<Id, Node>,
    places: Instant,
    /// Something may have moved that was not looked at.
    late: bool,
}

/// Tells one window.
pub struct Speaker {
    voices: HashMap<Part, Voice>,
    order: Vec<Part>,
    /// The nodes of the window itself, as they were told.
    sent: HashMap<NodeId, Node>,
    focus: NodeId,
    focused: bool,
    /// For the trees, the nodes that stand for them, and the runs.
    next: u64,
    last: Option<Instant>,
}

/// Runs have numbers of their own, which no node of a document has.
const RUNS: u64 = 1 << 63;

fn kit_role(node: &ax::Node) -> Role {
    use ax::Role as R;
    match node.role {
        R::RootWebArea => Role::RootWebArea,
        R::StaticText => Role::Label,
        R::ListMarker => Role::ListMarker,
        R::LineBreak => Role::LineBreak,
        // Its text is in it. A label of AccessKit is a text.
        R::Generic | R::None | R::Label => {
            if node.ignored() || node.role == R::Label {
                Role::GenericContainer
            } else {
                Role::Group
            }
        }
        R::Alert => Role::Alert,
        R::AlertDialog => Role::AlertDialog,
        R::Application => Role::Application,
        R::Article => Role::Article,
        R::Banner => Role::Banner,
        R::Blockquote => Role::Blockquote,
        R::Button => Role::Button,
        R::Caption => Role::Caption,
        R::Cell => Role::Cell,
        R::Checkbox => Role::CheckBox,
        R::Code => Role::Code,
        R::ColumnHeader => Role::ColumnHeader,
        R::ComboBox if node.state.editable => Role::EditableComboBox,
        R::ComboBox => Role::ComboBox,
        R::Comment => Role::Comment,
        R::Complementary => Role::Complementary,
        R::ContentInfo => Role::ContentInfo,
        R::Definition => Role::Definition,
        R::Deletion => Role::ContentDeletion,
        R::Dialog => Role::Dialog,
        R::Directory | R::List => Role::List,
        R::Document => Role::Document,
        R::Emphasis => Role::Emphasis,
        R::Feed => Role::Feed,
        R::Figure => Role::Figure,
        R::Form => Role::Form,
        R::Grid => Role::Grid,
        R::GridCell => Role::GridCell,
        R::Group => Role::Group,
        R::Heading => Role::Heading,
        R::Image => Role::Image,
        R::Insertion => Role::ContentInsertion,
        R::Link => Role::Link,
        R::ListBox => Role::ListBox,
        R::ListItem => Role::ListItem,
        R::Log => Role::Log,
        R::Main => Role::Main,
        R::Mark => Role::Mark,
        R::Marquee => Role::Marquee,
        R::Math => Role::Math,
        R::Menu => Role::Menu,
        R::MenuBar => Role::MenuBar,
        R::MenuItem => Role::MenuItem,
        R::MenuItemCheckbox => Role::MenuItemCheckBox,
        R::MenuItemRadio => Role::MenuItemRadio,
        R::Meter => Role::Meter,
        R::Navigation => Role::Navigation,
        R::Note => Role::Note,
        R::Option => Role::ListBoxOption,
        R::Paragraph => Role::Paragraph,
        R::ProgressBar => Role::ProgressIndicator,
        R::Radio => Role::RadioButton,
        R::RadioGroup => Role::RadioGroup,
        R::Region => Role::Region,
        R::Row => Role::Row,
        R::RowGroup => Role::RowGroup,
        R::RowHeader => Role::RowHeader,
        R::ScrollBar => Role::ScrollBar,
        R::Search => Role::Search,
        R::SearchBox => Role::SearchInput,
        R::SectionFooter => Role::SectionFooter,
        R::SectionHeader => Role::SectionHeader,
        R::Separator => Role::Splitter,
        R::Slider => Role::Slider,
        R::SpinButton => Role::SpinButton,
        R::Status => Role::Status,
        R::Strong => Role::Strong,
        R::Subscript | R::Superscript => Role::GenericContainer,
        R::Suggestion => Role::Suggestion,
        R::Switch => Role::Switch,
        R::Tab => Role::Tab,
        R::Table => Role::Table,
        R::TabList => Role::TabList,
        R::TabPanel => Role::TabPanel,
        R::Term => Role::Term,
        R::TextBox if node.state.secret => Role::PasswordInput,
        R::TextBox if node.state.multiline => Role::MultilineTextInput,
        R::TextBox => Role::TextInput,
        R::Time => Role::Time,
        R::Timer => Role::Timer,
        R::Toolbar => Role::Toolbar,
        R::Tooltip => Role::Tooltip,
        R::Tree => Role::Tree,
        R::TreeGrid => Role::TreeGrid,
        R::TreeItem => Role::TreeItem,
        R::Abbr => Role::Abbr,
        R::Audio => Role::Audio,
        R::Canvas => Role::Canvas,
        R::ColorWell => Role::ColorWell,
        R::Date => Role::DateInput,
        R::DateTime => Role::DateTimeInput,
        R::DescriptionList => Role::DescriptionList,
        R::Disclosure => Role::DisclosureTriangle,
        R::Figcaption => Role::FigureCaption,
        R::Iframe => Role::Iframe,
        R::InputTime => Role::TimeInput,
        R::Legend => Role::Legend,
        R::Ruby => Role::Ruby,
        R::RubyAnnotation => Role::RubyAnnotation,
        R::Video => Role::Video,
    }
}

fn toggled(state: ax::Tristate) -> Toggled {
    match state {
        ax::Tristate::False => Toggled::False,
        ax::Tristate::True => Toggled::True,
        ax::Tristate::Mixed => Toggled::Mixed,
    }
}

/// Sets something of a node.
type Put<T> = fn(&mut Node, T);
/// Turns something of a node on.
type Turn = fn(&mut Node);

fn set_state(out: &mut Node, node: &ax::Node) {
    let s = &node.state;
    let flags: [(bool, Turn); 7] = [
        (s.disabled, Node::set_disabled),
        (s.read_only, Node::set_read_only),
        (s.required, Node::set_required),
        (s.multiselectable, Node::set_multiselectable),
        (s.modal, Node::set_modal),
        (s.busy, Node::set_busy),
        (s.atomic && s.live.is_some(), Node::set_live_atomic),
    ];
    for (_, set) in flags.iter().filter(|(on, _)| *on) {
        set(out);
    }
    if let Some(on) = s.checked.or(s.pressed) {
        out.set_toggled(toggled(on));
    }
    if let Some(on) = s.selected {
        out.set_selected(on);
    }
    if let Some(open) = s.expanded {
        out.set_expanded(open);
    }
    if let Some(why) = s.invalid {
        out.set_invalid(match why {
            ax::Invalid::True => Invalid::True,
            ax::Invalid::Grammar => Invalid::Grammar,
            ax::Invalid::Spelling => Invalid::Spelling,
        });
    }
    if let Some(live) = s.live {
        out.set_live(match live {
            ax::Live::Polite => Live::Polite,
            ax::Live::Assertive => Live::Assertive,
        });
    }
    if let Some(popup) = s.popup {
        out.set_has_popup(match popup {
            ax::Popup::Menu => HasPopup::Menu,
            ax::Popup::ListBox => HasPopup::Listbox,
            ax::Popup::Tree => HasPopup::Tree,
            ax::Popup::Grid => HasPopup::Grid,
            ax::Popup::Dialog => HasPopup::Dialog,
        });
    }
    if let Some(current) = s.current {
        out.set_aria_current(match current {
            ax::Current::True => AriaCurrent::True,
            ax::Current::Page => AriaCurrent::Page,
            ax::Current::Step => AriaCurrent::Step,
            ax::Current::Location => AriaCurrent::Location,
            ax::Current::Date => AriaCurrent::Date,
            ax::Current::Time => AriaCurrent::Time,
        });
    }
    if let Some(sort) = s.sort {
        out.set_sort_direction(match sort {
            ax::Sort::Ascending => SortDirection::Ascending,
            ax::Sort::Descending => SortDirection::Descending,
            ax::Sort::Other => SortDirection::Other,
        });
    }
    if let Some(complete) = s.complete {
        out.set_auto_complete(match complete {
            ax::Complete::Inline => AutoComplete::Inline,
            ax::Complete::List => AutoComplete::List,
            ax::Complete::Both => AutoComplete::Both,
        });
    }
    if let Some(vertical) = s.vertical {
        out.set_orientation(if vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        });
    }
    // Here these count from 0, in ARIA from 1.
    let from_zero: [(Option<usize>, Put<usize>); 4] = [
        (s.level, Node::set_level),
        (s.position, Node::set_position_in_set),
        (s.row, Node::set_row_index),
        (s.column, Node::set_column_index),
    ];
    for (value, set) in from_zero {
        if let Some(value) = value {
            set(out, value.saturating_sub(1));
        }
    }
    let counts: [(Option<usize>, Put<usize>); 5] = [
        (s.set_size, Node::set_size_of_set),
        (s.row_span, Node::set_row_span),
        (s.column_span, Node::set_column_span),
        (s.rows, Node::set_row_count),
        (s.columns, Node::set_column_count),
    ];
    for (value, set) in counts {
        if let Some(value) = value {
            set(out, value);
        }
    }
    if let Some(range) = s.range {
        let numbers: [(Option<f64>, Put<f64>); 4] = [
            (range.now, Node::set_numeric_value),
            (range.min, Node::set_min_numeric_value),
            (range.max, Node::set_max_numeric_value),
            (range.step, Node::set_numeric_value_step),
        ];
        for (value, set) in numbers {
            if let Some(value) = value.filter(|v| v.is_finite()) {
                set(out, value);
            }
        }
    }
    let texts: [(&Option<String>, Put<String>); 8] = [
        (&s.value, Node::set_value),
        (&s.url, Node::set_url),
        (&s.placeholder, Node::set_placeholder),
        (&s.role_description, Node::set_role_description),
        (&s.shortcut, Node::set_keyboard_shortcut),
        (&s.access_key, Node::set_access_key),
        (&s.language, Node::set_language),
        (&s.html_id, Node::set_html_id),
    ];
    for (value, set) in texts {
        if let Some(value) = value {
            set(out, value.clone());
        }
    }
}

fn set_actions(out: &mut Node, node: &ax::Node) {
    let s = &node.state;
    out.add_action(Kit::ScrollIntoView);
    if node.place.scroll.is_some() {
        for action in [
            Kit::ScrollUp,
            Kit::ScrollDown,
            Kit::ScrollLeft,
            Kit::ScrollRight,
            Kit::SetScrollOffset,
        ] {
            out.add_action(action);
        }
    }
    if node.text.is_some() {
        out.add_action(Kit::SetTextSelection);
    }
    if s.disabled {
        return;
    }
    if s.focusable {
        out.add_action(Kit::Focus);
        out.add_action(Kit::Blur);
        out.add_action(Kit::ShowContextMenu);
    }
    if s.clickable {
        out.add_action(Kit::Click);
    }
    if s.expanded.is_some() {
        out.add_action(Kit::Expand);
        out.add_action(Kit::Collapse);
    }
    if !s.read_only && (s.editable || node.role == ax::Role::Slider) {
        out.add_action(Kit::SetValue);
        if s.editable {
            out.add_action(Kit::ReplaceSelectedText);
        }
    }
    if !s.read_only && matches!(node.role, ax::Role::Slider | ax::Role::SpinButton) {
        out.add_action(Kit::Increment);
        out.add_action(Kit::Decrement);
    }
}

/// The scroll offset is in the place of the node itself, so that nothing in it
/// changes with it.
fn set_place(out: &mut Node, place: &ax::Place) {
    let [sx, sy, mx, my] = place.scroll.unwrap_or_default();
    let (x, y) = (place.x - sx, place.y - sy);
    if x != 0.0 || y != 0.0 {
        out.set_transform(Affine::translate((x, y)));
    }
    if place.known {
        out.set_bounds(Rect::new(sx, sy, sx + place.width, sy + place.height));
    }
    if place.scroll.is_some() {
        out.set_scroll_x(sx);
        out.set_scroll_x_min(0.0);
        out.set_scroll_x_max(mx);
        out.set_scroll_y(sy);
        out.set_scroll_y_min(0.0);
        out.set_scroll_y_max(my);
    }
}

/// A piece of a line, short enough for AccessKit.
struct Piece {
    /// The first byte of it in the text.
    from: usize,
    node: Node,
    /// Whether the one before is on the same line.
    goes_on: bool,
}

fn pieces(text: &Text) -> Vec<Piece> {
    let mut out = Vec::new();
    for run in &text.runs {
        let mut byte = run.range.start;
        let count = run.chars.len();
        let mut at = 0;
        loop {
            let to = (at + RUN).min(count);
            let chars = &run.chars[at..to];
            let length: usize = chars.iter().map(|n| usize::from(*n)).sum();
            let mut node = Node::new(Role::TextRun);
            node.set_value(text.text.get(byte..byte + length).unwrap_or_default());
            let (first, last) = (at.min(count), to);
            let left = run.places.get(first).copied().unwrap_or(0.0);
            let places: Vec<f32> = run.places[first..last].iter().map(|p| p - left).collect();
            let widths = &run.widths[first..last];
            let end = places.iter().zip(widths).map(|(p, w)| p + w);
            let width = end.fold(0.0f32, f32::max);
            // The places of the characters go in the direction of the text.
            let x = if run.rtl {
                run.x + run.width - left - width
            } else {
                run.x + left
            };
            let words = run.words.iter().map(|w| usize::from(*w));
            let words = words.filter(|w| (at..to).contains(w));
            node.set_word_starts(words.map(|w| (w - at) as u8).collect::<Vec<_>>());
            node.set_character_lengths(chars.to_vec());
            node.set_character_positions(places);
            node.set_character_widths(widths.to_vec());
            node.set_text_direction(if run.rtl {
                TextDirection::RightToLeft
            } else {
                TextDirection::LeftToRight
            });
            let corner = Point::new(f64::from(x), f64::from(run.y));
            let far = Point::new(
                corner.x + f64::from(width),
                corner.y + f64::from(run.height),
            );
            node.set_bounds(Rect::from_points(corner, far));
            out.push(Piece {
                from: byte,
                node,
                goes_on: at > 0,
            });
            byte += length;
            at = to;
            if at >= count {
                break;
            }
        }
    }
    out
}

/// The run a byte of the text is in, and the character of it.
fn position(pieces: &[Piece], first: u64, byte: usize) -> TextPosition {
    // At the end of a line the caret belongs to the start of the next one, unless
    // there is none.
    let at = pieces.iter().rposition(|p| p.from <= byte).unwrap_or(0);
    let piece = &pieces[at];
    let mut left = byte.saturating_sub(piece.from);
    let mut character_index = 0;
    for length in piece.node.character_lengths() {
        if left < usize::from(*length) {
            break;
        }
        left -= usize::from(*length);
        character_index += 1;
    }
    TextPosition {
        node: NodeId(first + at as u64),
        character_index,
    }
}

impl Voice {
    /// A node and the runs of its text, as AccessKit wants them.
    fn told(&mut self, id: Id, next: &mut u64, out: &mut Vec<(NodeId, Node)>) {
        let Some(node) = self.tree.get(id) else {
            return;
        };
        let bare = !self.page && id == self.tree.root();
        let role = if bare {
            Role::GenericContainer
        } else {
            kit_role(node)
        };
        let mut kit = Node::new(role);
        let mut children: Vec<NodeId> = node.children.iter().map(|c| NodeId(c.0)).collect();
        if role != Role::GenericContainer {
            set_state(&mut kit, node);
            set_actions(&mut kit, node);
            if role == Role::Label {
                kit.set_value(node.name.clone());
            } else if !node.name.is_empty() {
                kit.set_label(node.name.clone());
            }
            if !node.description.is_empty() {
                kit.set_description(node.description.clone());
            }
        }
        set_place(&mut kit, &node.place);
        if let Some(text) = &node.text {
            let pieces = pieces(text);
            let first = *self.numbers.entry(id).or_insert_with(|| {
                *next += 1;
                // More lines than any text has.
                RUNS | (*next << 24)
            });
            if let Some((a, b)) = text.selection {
                kit.set_text_selection(TextSelection {
                    anchor: position(&pieces, first, a),
                    focus: position(&pieces, first, b),
                });
            }
            let count = pieces.len();
            let joins: Vec<bool> = pieces.iter().map(|p| p.goes_on).collect();
            for (i, piece) in pieces.into_iter().enumerate() {
                let own = NodeId(first + i as u64);
                let mut run = piece.node;
                if piece.goes_on {
                    run.set_previous_on_line(NodeId(own.0 - 1));
                }
                if i + 1 < count && joins[i + 1] {
                    run.set_next_on_line(NodeId(own.0 + 1));
                }
                self.runs.insert(own, (id, piece.from));
                children.push(own);
                out.push((own, run));
            }
        }
        kit.set_children(children);
        if self.relate(id, &mut kit) {
            self.related.insert(id, kit.clone());
        } else {
            self.related.remove(&id);
        }
        out.push((NodeId(id.0), kit));
    }

    /// Those a node names that are there. True when it names any at all.
    fn relate(&self, id: Id, kit: &mut Node) -> bool {
        let Some(node) = self.tree.get(id) else {
            return false;
        };
        let there = |all: &[Id]| -> Vec<NodeId> {
            let all = all.iter().filter(|i| self.tree.get(**i).is_some());
            all.map(|i| NodeId(i.0)).collect()
        };
        kit.set_controls(there(&node.controls));
        kit.set_labelled_by(there(&node.labelled_by));
        kit.set_described_by(there(&node.described_by));
        kit.set_details(there(&node.details));
        kit.set_flow_to(there(&node.flows_to));
        match there(node.error.as_slice()).first() {
            Some(error) => kit.set_error_message(*error),
            None => kit.clear_error_message(),
        }
        match there(node.active.as_slice()).first() {
            Some(active) => kit.set_active_descendant(*active),
            None => kit.clear_active_descendant(),
        }
        !(node.controls.is_empty()
            && node.labelled_by.is_empty()
            && node.described_by.is_empty()
            && node.details.is_empty()
            && node.flows_to.is_empty())
            || node.error.is_some()
            || node.active.is_some()
    }

    fn update(&mut self, nodes: Vec<(NodeId, Node)>, whole: bool) -> TreeUpdate {
        TreeUpdate {
            nodes,
            tree: whole.then(|| TreeInfo::new(NodeId(self.tree.root().0))),
            tree_id: self.id,
            focus: NodeId(self.tree.focus().0),
        }
    }

    fn all(&mut self, next: &mut u64) -> TreeUpdate {
        let mut nodes = Vec::new();
        for id in self.tree.all() {
            self.told(id, next, &mut nodes);
        }
        self.update(nodes, true)
    }

    /// What changed in the document since the last look.
    fn changes(&mut self, shown: &mut Shown<'_>, next: &mut u64) -> Option<TreeUpdate> {
        shown.doc.resolve();
        let due = self.places.elapsed() >= PLACES;
        let extent = if due { Extent::Places } else { Extent::Content };
        let root = self.tree.root();
        let changes = self.tree.update(shown.doc, shown.focus, extent);
        if due {
            self.places = Instant::now();
        }
        self.late = !due;
        for id in &changes.removed {
            self.related.remove(id);
            if self.numbers.remove(id).is_some() {
                self.runs.retain(|_, (of, _)| of != id);
            }
        }
        if self.tree.root() != root {
            return Some(self.all(next));
        }
        let mut nodes = Vec::new();
        for id in &changes.nodes {
            self.told(*id, next, &mut nodes);
        }
        // Whom others name may have come or gone.
        let told: HashSet<Id> = changes.nodes.iter().copied().collect();
        let others: Vec<Id> = self
            .related
            .keys()
            .filter(|i| !told.contains(i))
            .copied()
            .collect();
        for id in others {
            let before = &self.related[&id];
            let mut now = before.clone();
            self.relate(id, &mut now);
            if now != *before {
                self.related.insert(id, now.clone());
                nodes.push((NodeId(id.0), now));
            }
        }
        (!nodes.is_empty() || changes.focus).then(|| self.update(nodes, false))
    }

    /// The text a run is of and the byte of it a character starts at.
    fn byte(&self, position: &TextPosition) -> Option<(Id, usize)> {
        let (id, from) = *self.runs.get(&position.node)?;
        let text = self.tree.get(id)?.text.as_ref()?;
        let chars = text.runs.iter().flat_map(|r| {
            let mut at = r.range.start;
            r.chars.iter().map(move |n| {
                let start = at;
                at += usize::from(*n);
                start
            })
        });
        let mut after = chars
            .skip_while(|b| *b < from)
            .skip(position.character_index);
        Some((id, after.next().unwrap_or(text.text.len())))
    }
}

pub struct Asked {
    part: Part,
    document: u64,
    id: Id,
    target: Target,
    action: Action,
}

impl Asked {
    /// Does it. Nothing here is borrowed meanwhile: a page may show a dialog.
    pub fn act(self, win: &Rc<Win>) {
        let (node, action) = (self.id.node(), self.action);
        match self.part {
            Part::Bar => popup::bar_action(win, node, &action),
            Part::Menu(surface) => popup::menu_action(surface, node, &action),
            Part::Dialog(surface) => dialog::action(surface, node, &action),
            Part::View(view) => {
                let found = win.views.borrow().iter().find(|v| v.id == view).cloned();
                let Some(view) = found else { return };
                if action == Action::Focus {
                    win.focus.set(Some(view.id));
                }
                view.with(move |page| {
                    if page.document() == self.document {
                        page.act(&self.target, &action);
                    }
                });
            }
        }
    }
}

impl Speaker {
    pub fn new() -> Self {
        Self {
            voices: HashMap::new(),
            order: Vec::new(),
            sent: HashMap::new(),
            focus: WINDOW,
            focused: false,
            next: WINDOW.0,
            last: None,
        }
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// When to look again, if it is too early now.
    pub fn wait(&self) -> Option<Instant> {
        let at = self.last? + PAUSE;
        (at > Instant::now()).then_some(at)
    }

    /// When the places have to be looked at though nothing else happens.
    pub fn due(&self) -> Option<Instant> {
        let late = self.voices.values().filter(|v| v.late);
        late.map(|v| v.places + PLACES).min()
    }

    fn graft(tree: TreeId, shown: &Shown<'_>) -> Node {
        let mut node = Node::new(Role::GenericContainer);
        node.set_tree_id(tree);
        let place = Affine::translate(shown.at) * Affine::scale(shown.scale);
        node.set_transform(place);
        node
    }

    /// Looks at one document. The result is what to tell of it once the window
    /// has a place for it.
    fn look(&mut self, part: Part, mut shown: Shown<'_>) -> Option<TreeUpdate> {
        self.order.push(part);
        let known = self
            .voices
            .get(&part)
            .is_some_and(|v| v.document == shown.document);
        if !known {
            shown.doc.resolve();
            let mut tree = Tree::new(shown.doc);
            if shown.focus.is_some() {
                tree.update(shown.doc, shown.focus, Extent::Places);
            }
            let id = TreeId(Uuid::from_u128(u128::from(self.number())));
            let graft = NodeId(self.number());
            let mut voice = Voice {
                page: matches!(part, Part::View(_)),
                document: shown.document,
                tree,
                id,
                graft,
                graft_node: Self::graft(id, &shown),
                runs: HashMap::new(),
                numbers: HashMap::new(),
                related: HashMap::new(),
                places: Instant::now(),
                late: false,
            };
            let update = voice.all(&mut self.next);
            self.voices.insert(part, voice);
            return Some(update);
        }
        let voice = self.voices.get_mut(&part)?;
        voice.graft_node = Self::graft(voice.id, &shown);
        voice.changes(&mut shown, &mut self.next)
    }

    /// A document that is busy stays as it is.
    fn keep(&mut self, part: Part) {
        if self.voices.contains_key(&part) {
            self.order.push(part);
        }
    }

    fn window_node(&self, win: &Win) -> Node {
        let mut node = Node::new(Role::Window);
        node.set_label(win.title.borrow().clone());
        let (width, height) = win.os.size();
        node.set_bounds(Rect::new(0.0, 0.0, f64::from(width), f64::from(height)));
        let parts = self.order.iter().filter_map(|p| self.voices.get(p));
        node.set_children(parts.map(|v| v.graft).collect::<Vec<_>>());
        node
    }

    /// Looks at everything in the window and tells it what changed.
    pub fn speak(&mut self, win: &Win) {
        self.last = Some(Instant::now());
        self.order.clear();
        let mut updates = Vec::new();
        let scale = win.os.scale();
        let views = win.views.borrow().clone();
        if let Some(bar) = &mut *win.bar.borrow_mut() {
            updates.extend(self.look(Part::Bar, bar.shown()));
        }
        let top = f64::from(win.top());
        for view in &views {
            let part = Part::View(view.id);
            let area = view.area.get();
            let told = view.now(|page| {
                let document = page.document();
                let doc = page.doc.as_mut()?;
                let shown = Shown {
                    doc,
                    document,
                    focus: None,
                    at: (f64::from(area.x), f64::from(area.y) + top),
                    scale: scale * view.zoom.get(),
                };
                Some(self.look(part, shown))
            });
            match told {
                Some(told) => updates.extend(told.flatten()),
                None => self.keep(part),
            }
        }
        let mut last = None;
        popup::shown(win.id, &mut |surface, shown| {
            last = Some(Part::Menu(surface));
            updates.extend(self.look(Part::Menu(surface), shown));
        });
        dialog::shown(win.id, &mut |surface, shown| {
            last = Some(Part::Dialog(surface));
            updates.extend(self.look(Part::Dialog(surface), shown));
        });
        let order: HashSet<Part> = self.order.iter().copied().collect();
        self.voices.retain(|p, _| order.contains(p));

        let part = last.or_else(|| win.focused().map(|v| Part::View(v.id)));
        let focus = part
            .and_then(|p| self.voices.get(&p))
            .map_or(WINDOW, |v| v.graft);
        let focused = win.active.get() || last.is_some();
        let first = self.sent.is_empty();
        let mut now: HashMap<NodeId, Node> = HashMap::new();
        for voice in self.voices.values() {
            now.insert(voice.graft, voice.graft_node.clone());
        }
        now.insert(WINDOW, self.window_node(win));
        let new = now
            .iter()
            .filter(|(id, node)| self.sent.get(id) != Some(node));
        let root: Vec<_> = new.map(|(id, node)| (*id, node.clone())).collect();
        self.sent = now;

        let say = |update| win.os.access(Access { update, focused });
        let of_window = |nodes, tree, focus| TreeUpdate {
            nodes,
            tree,
            tree_id: TreeId::ROOT,
            focus,
        };
        let info = || TreeInfo {
            root: WINDOW,
            toolkit_name: Some("Krate".into()),
            toolkit_version: Some(env!("CARGO_PKG_VERSION").into()),
        };
        // A document gets its place before it is told, and the focus after that.
        // The one that had the focus may be gone.
        let before = Some(self.focus).filter(|f| self.sent.contains_key(f));
        let before = before.unwrap_or(WINDOW);
        if !root.is_empty() || focused != self.focused {
            say(of_window(root, first.then(info), before));
        }
        for update in updates {
            say(update);
        }
        if focus != before || focus != self.focus {
            say(of_window(Vec::new(), None, focus));
        }
        self.focus = focus;
        self.focused = focused;
    }

    /// What an assistive technology asks for, of which part and of which document.
    pub fn asked(&self, request: &ActionRequest) -> Option<Asked> {
        let mut voices = self.voices.iter();
        let (part, voice) = voices.find(|(_, v)| v.id == request.target_tree)?;
        let run = voice.runs.get(&request.target_node);
        let id = run.map_or(Id(request.target_node.0), |(id, _)| *id);
        Some(Asked {
            part: *part,
            document: voice.document,
            id,
            target: voice.tree.target(id)?,
            action: Self::action(voice, request)?,
        })
    }

    fn action(voice: &Voice, request: &ActionRequest) -> Option<Action> {
        let data = request.data.as_ref();
        Some(match request.action {
            Kit::Click => Action::Press,
            Kit::Focus => Action::Focus,
            Kit::Blur => Action::Blur,
            Kit::Expand => Action::Expand,
            Kit::Collapse => Action::Collapse,
            Kit::Increment => Action::Increment,
            Kit::Decrement => Action::Decrement,
            Kit::SetValue => Action::SetValue(match data? {
                ActionData::Value(text) => text.to_string(),
                ActionData::NumericValue(number) => number.to_string(),
                _ => return None,
            }),
            Kit::ReplaceSelectedText => match data? {
                ActionData::Value(text) => Action::Replace(text.to_string()),
                _ => return None,
            },
            Kit::ScrollIntoView => Action::ScrollIntoView(match data {
                Some(ActionData::ScrollHint(hint)) => match hint {
                    accesskit::ScrollHint::TopLeft
                    | accesskit::ScrollHint::TopEdge
                    | accesskit::ScrollHint::LeftEdge => Scroll::Start,
                    accesskit::ScrollHint::BottomRight
                    | accesskit::ScrollHint::BottomEdge
                    | accesskit::ScrollHint::RightEdge => Scroll::End,
                },
                _ => Scroll::Nearest,
            }),
            Kit::ScrollUp | Kit::ScrollDown | Kit::ScrollLeft | Kit::ScrollRight => {
                let by = match data {
                    Some(ActionData::ScrollUnit(accesskit::ScrollUnit::Item)) => 0.1,
                    _ => 0.9,
                };
                match request.action {
                    Kit::ScrollUp => Action::ScrollBy(0.0, -by),
                    Kit::ScrollDown => Action::ScrollBy(0.0, by),
                    Kit::ScrollLeft => Action::ScrollBy(-by, 0.0),
                    _ => Action::ScrollBy(by, 0.0),
                }
            }
            Kit::SetScrollOffset => match data? {
                ActionData::SetScrollOffset(to) => Action::ScrollTo(to.x, to.y),
                _ => return None,
            },
            Kit::ScrollToPoint => Action::ScrollIntoView(Scroll::Start),
            Kit::SetTextSelection => match data? {
                ActionData::SetTextSelection(selection) => Action::Select {
                    from: voice.byte(&selection.anchor)?,
                    to: voice.byte(&selection.focus)?,
                },
                _ => return None,
            },
            Kit::ShowContextMenu => Action::ContextMenu,
            _ => return None,
        })
    }
}
