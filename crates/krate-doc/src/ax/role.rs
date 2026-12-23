//! Roles: what an element is, by its `role` attribute (ARIA 1.2) or its tag
//! (HTML-AAM).

use super::dom::{ancestors, attr, attr_flag, has_attr, tag};
use blitz_dom::{BaseDocument, NodeId};

macro_rules! roles {
    ($($(#[$doc:meta])* $name:ident $text:literal,)*) => {
        /// What something is to a screen reader. The names are those of ARIA,
        /// and for what ARIA has no role for those browsers show.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Role { $($(#[$doc])* $name,)* }

        impl Role {
            pub fn name(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }
            const ALL: &'static [(Role, &'static str)] = &[$((Role::$name, $text),)*];
        }
    };
}

roles! {
    RootWebArea "RootWebArea",
    StaticText "StaticText",
    ListMarker "ListMarker",
    LineBreak "LineBreak",
    /// Nothing to tell of the element itself, only of what is in it.
    Generic "generic",
    /// The page said that the element means nothing.
    None "none",
    Alert "alert",
    AlertDialog "alertdialog",
    Application "application",
    Article "article",
    Banner "banner",
    Blockquote "blockquote",
    Button "button",
    Caption "caption",
    Cell "cell",
    Checkbox "checkbox",
    Code "code",
    ColumnHeader "columnheader",
    ComboBox "combobox",
    Comment "comment",
    Complementary "complementary",
    ContentInfo "contentinfo",
    Definition "definition",
    Deletion "deletion",
    Dialog "dialog",
    Directory "directory",
    Document "document",
    Emphasis "emphasis",
    Feed "feed",
    Figure "figure",
    Form "form",
    Grid "grid",
    GridCell "gridcell",
    Group "group",
    Heading "heading",
    Image "image",
    Insertion "insertion",
    Link "link",
    List "list",
    ListBox "listbox",
    ListItem "listitem",
    Log "log",
    Main "main",
    Mark "mark",
    Marquee "marquee",
    Math "math",
    Menu "menu",
    MenuBar "menubar",
    MenuItem "menuitem",
    MenuItemCheckbox "menuitemcheckbox",
    MenuItemRadio "menuitemradio",
    Meter "meter",
    Navigation "navigation",
    Note "note",
    Option "option",
    Paragraph "paragraph",
    ProgressBar "progressbar",
    Radio "radio",
    RadioGroup "radiogroup",
    Region "region",
    Row "row",
    RowGroup "rowgroup",
    RowHeader "rowheader",
    ScrollBar "scrollbar",
    Search "search",
    SearchBox "searchbox",
    SectionFooter "sectionfooter",
    SectionHeader "sectionheader",
    Separator "separator",
    Slider "slider",
    SpinButton "spinbutton",
    Status "status",
    Strong "strong",
    Subscript "subscript",
    Suggestion "suggestion",
    Superscript "superscript",
    Switch "switch",
    Tab "tab",
    Table "table",
    TabList "tablist",
    TabPanel "tabpanel",
    Term "term",
    TextBox "textbox",
    Time "time",
    Timer "timer",
    Toolbar "toolbar",
    Tooltip "tooltip",
    Tree "tree",
    TreeGrid "treegrid",
    TreeItem "treeitem",
    Abbr "Abbr",
    Audio "Audio",
    Canvas "Canvas",
    ColorWell "ColorWell",
    Date "Date",
    DateTime "DateTime",
    DescriptionList "DescriptionList",
    Disclosure "DisclosureTriangle",
    Figcaption "Figcaption",
    Iframe "Iframe",
    InputTime "InputTime",
    Label "LabelText",
    Legend "Legend",
    Ruby "ruby",
    RubyAnnotation "rubyannotation",
    Video "Video",
}

impl Role {
    /// The first role of a `role` attribute that there is.
    pub fn parse(value: &str) -> Option<Self> {
        value.split_ascii_whitespace().find_map(|word| {
            let word = word.to_ascii_lowercase();
            match &*word {
                "presentation" => return Some(Self::None),
                "img" => return Some(Self::Image),
                "doc-subtitle" => return Some(Self::Heading),
                "doc-backlink" | "doc-biblioref" | "doc-glossref" | "doc-noteref" => {
                    return Some(Self::Link)
                }
                "doc-toc" | "doc-index" | "doc-pagelist" => return Some(Self::Navigation),
                "doc-notice" | "doc-tip" => return Some(Self::Note),
                "doc-pagebreak" => return Some(Self::Separator),
                "doc-cover" => return Some(Self::Image),
                _ => {}
            }
            // The names with capitals are not for pages.
            Self::ALL
                .iter()
                .find(|(role, name)| *name == word && !role.internal())
                .map(|(role, _)| *role)
        })
    }

    /// Not a role a page can ask for.
    fn internal(self) -> bool {
        matches!(
            self,
            Self::SectionFooter | Self::SectionHeader | Self::Ruby | Self::RubyAnnotation
        ) || self.name().starts_with(|c: char| c.is_ascii_uppercase())
    }

    /// Whether what is in it names it.
    pub fn named_by_content(self) -> bool {
        matches!(
            self,
            Self::Button
                | Self::Cell
                | Self::Checkbox
                | Self::ColumnHeader
                | Self::GridCell
                | Self::Heading
                | Self::Link
                | Self::MenuItem
                | Self::MenuItemCheckbox
                | Self::MenuItemRadio
                | Self::Option
                | Self::Radio
                | Self::Row
                | Self::RowHeader
                | Self::Switch
                | Self::Tab
                | Self::Term
                | Self::Tooltip
                | Self::TreeItem
                | Self::Disclosure
        )
    }

    /// Roles a label of the page must not name (ARIA 1.2, 5.2.8.6).
    pub fn takes_no_name(self) -> bool {
        matches!(
            self,
            Self::Caption
                | Self::Code
                | Self::Deletion
                | Self::Emphasis
                | Self::Insertion
                | Self::None
                | Self::Paragraph
                | Self::Strong
                | Self::Subscript
                | Self::Superscript
        )
    }

    /// Whether what is in it is only its look.
    pub fn is_leaf(self) -> bool {
        matches!(
            self,
            Self::Checkbox
                | Self::Image
                | Self::Meter
                | Self::MenuItemCheckbox
                | Self::MenuItemRadio
                | Self::Option
                | Self::ProgressBar
                | Self::Radio
                | Self::ScrollBar
                | Self::Separator
                | Self::Slider
                | Self::Switch
                | Self::Canvas
                | Self::Iframe
        )
    }

    pub fn is_text_field(self) -> bool {
        matches!(
            self,
            Self::TextBox | Self::SearchBox | Self::SpinButton | Self::Date | Self::DateTime
        )
    }

    /// Has a value between two ends.
    pub fn is_range(self) -> bool {
        matches!(
            self,
            Self::Meter | Self::ProgressBar | Self::ScrollBar | Self::Slider | Self::SpinButton
        )
    }

    pub fn is_table(self) -> bool {
        matches!(self, Self::Table | Self::Grid | Self::TreeGrid)
    }

    pub fn is_cell(self) -> bool {
        matches!(
            self,
            Self::Cell | Self::GridCell | Self::ColumnHeader | Self::RowHeader
        )
    }

    /// The items of a container that are counted.
    pub fn counts(self, item: Role) -> bool {
        match self {
            Self::List | Self::Directory => item == Self::ListItem,
            Self::Feed => item == Self::Article,
            Self::ListBox | Self::ComboBox => item == Self::Option,
            Self::Menu | Self::MenuBar => matches!(
                item,
                Self::MenuItem | Self::MenuItemCheckbox | Self::MenuItemRadio
            ),
            Self::TabList => item == Self::Tab,
            Self::Tree => item == Self::TreeItem,
            Self::RadioGroup => item == Self::Radio,
            _ => false,
        }
    }
}

/// ARIA attributes that every element may have. One of them keeps an element from
/// being presentational.
const GLOBAL: &[&str] = &[
    "aria-atomic",
    "aria-busy",
    "aria-controls",
    "aria-current",
    "aria-describedby",
    "aria-description",
    "aria-details",
    "aria-dropeffect",
    "aria-flowto",
    "aria-grabbed",
    "aria-keyshortcuts",
    "aria-label",
    "aria-labelledby",
    "aria-live",
    "aria-owns",
    "aria-relevant",
    "aria-roledescription",
];

pub fn of(doc: &BaseDocument, id: NodeId) -> Role {
    let asked = attr(doc, id, "role").and_then(Role::parse);
    match asked {
        // Something that works or is described is not mere decoration.
        Some(Role::None)
            if crate::focusable(doc, id).is_some()
                || GLOBAL.iter().any(|a| has_attr(doc, id, a)) =>
        {
            implicit(doc, id)
        }
        Some(Role::Form | Role::Region) if !can_be_named(doc, id) => implicit(doc, id),
        Some(Role::Button) => Role::Button,
        // A button that opens something else than a menu stays what it is.
        Some(role) => role,
        None => inherited_none(doc, id).unwrap_or_else(|| implicit(doc, id)),
    }
}

/// The parts of a list or a table that is presentational are so too.
fn inherited_none(doc: &BaseDocument, id: NodeId) -> Option<Role> {
    let wanted: &[&str] = match tag(doc, id) {
        "li" => &["ul", "ol", "menu"],
        "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" => &["table"],
        _ => return None,
    };
    let owner = ancestors(doc, id).find(|a| wanted.contains(&tag(doc, *a)))?;
    let asked = attr(doc, owner, "role").and_then(Role::parse);
    (asked == Some(Role::None) && of(doc, owner) == Role::None).then_some(Role::None)
}

fn can_be_named(doc: &BaseDocument, id: NodeId) -> bool {
    ["aria-label", "aria-labelledby", "title"]
        .iter()
        .any(|a| attr(doc, id, a).is_some_and(|v| !v.trim().is_empty()))
}

/// Inside of an element that makes a header or a complement one of that part and
/// not of the page.
fn in_section(doc: &BaseDocument, id: NodeId, main: bool) -> bool {
    ancestors(doc, id).any(|a| match attr(doc, a, "role").and_then(Role::parse) {
        Some(role) => {
            matches!(
                role,
                Role::Article | Role::Complementary | Role::Navigation | Role::Region
            ) || (main && role == Role::Main)
        }
        None => {
            matches!(tag(doc, a), "article" | "aside" | "nav" | "section")
                || (main && tag(doc, a) == "main")
        }
    })
}

/// Whether the elements of a list keep their meaning: a list item needs a list.
fn in_list(doc: &BaseDocument, id: NodeId) -> bool {
    ancestors(doc, id).next().is_some_and(|p| {
        let role = attr(doc, p, "role").and_then(Role::parse);
        role.map_or(matches!(tag(doc, p), "ul" | "ol" | "menu"), |r| {
            matches!(r, Role::List | Role::Directory)
        })
    })
}

fn table_role(doc: &BaseDocument, id: NodeId) -> Role {
    ancestors(doc, id)
        .find(|a| tag(doc, *a) == "table")
        .map_or(Role::Generic, |t| of(doc, t))
}

/// A header cell belongs to its column, or to its row.
fn header_cell(doc: &BaseDocument, id: NodeId) -> Role {
    match attr(doc, id, "scope")
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("row" | "rowgroup") => return Role::RowHeader,
        Some("col" | "colgroup") => return Role::ColumnHeader,
        _ => {}
    }
    let Some(row) = ancestors(doc, id).find(|a| tag(doc, *a) == "tr") else {
        return Role::ColumnHeader;
    };
    let in_head = ancestors(doc, row)
        .next()
        .is_some_and(|p| tag(doc, p) == "thead");
    // Cells of data beside it make it the header of the row.
    let data = super::dom::elements(doc, row).any(|c| tag(doc, c) == "td");
    if data && !in_head {
        Role::RowHeader
    } else {
        Role::ColumnHeader
    }
}

/// Whether a `summary` is the one that opens its `details`.
pub fn summary_of(doc: &BaseDocument, id: NodeId) -> Option<NodeId> {
    if tag(doc, id) != "summary" {
        return None;
    }
    let details = ancestors(doc, id)
        .next()
        .filter(|p| tag(doc, *p) == "details")?;
    let first = super::dom::elements(doc, details).find(|c| tag(doc, *c) == "summary");
    (first == Some(id)).then_some(details)
}

pub fn implicit(doc: &BaseDocument, id: NodeId) -> Role {
    let kind = || attr(doc, id, "type").unwrap_or("").to_ascii_lowercase();
    match tag(doc, id) {
        "a" | "area" if has_attr(doc, id, "href") => Role::Link,
        "abbr" | "acronym" => Role::Abbr,
        "address" | "details" | "fieldset" | "optgroup" => Role::Group,
        "article" => Role::Article,
        "aside" if !in_section(doc, id, false) || can_be_named(doc, id) => Role::Complementary,
        "audio" => Role::Audio,
        "blockquote" => Role::Blockquote,
        "br" | "wbr" => Role::LineBreak,
        "button" => Role::Button,
        "canvas" => Role::Canvas,
        "caption" => Role::Caption,
        "code" => Role::Code,
        "dd" => Role::Definition,
        "del" | "s" => Role::Deletion,
        "dfn" | "dt" => Role::Term,
        "dialog" => Role::Dialog,
        "dl" => Role::DescriptionList,
        "em" => Role::Emphasis,
        "figcaption" => Role::Figcaption,
        "figure" => Role::Figure,
        "footer" if in_section(doc, id, true) => Role::SectionFooter,
        "footer" => Role::ContentInfo,
        "form" if can_be_named(doc, id) => Role::Form,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Role::Heading,
        "header" if in_section(doc, id, true) => Role::SectionHeader,
        "header" => Role::Banner,
        "hr" => Role::Separator,
        "iframe" | "frame" => Role::Iframe,
        "img" => match attr(doc, id, "alt") {
            Some("") if !can_be_named(doc, id) && crate::focusable(doc, id).is_none() => Role::None,
            _ => Role::Image,
        },
        "input" => match &*kind() {
            "button" | "submit" | "reset" | "image" => Role::Button,
            "checkbox" if attr_flag(doc, id, "switch") => Role::Switch,
            "checkbox" => Role::Checkbox,
            "radio" => Role::Radio,
            "range" => Role::Slider,
            "number" => Role::SpinButton,
            "color" => Role::ColorWell,
            "date" | "month" | "week" => Role::Date,
            "datetime-local" => Role::DateTime,
            "time" => Role::InputTime,
            "file" => Role::Button,
            _ if has_attr(doc, id, "list") => Role::ComboBox,
            "search" => Role::SearchBox,
            _ => Role::TextBox,
        },
        "ins" => Role::Insertion,
        "label" => Role::Label,
        "legend" => Role::Legend,
        "li" if in_list(doc, id) => Role::ListItem,
        "main" => Role::Main,
        "mark" => Role::Mark,
        "marquee" => Role::Marquee,
        "math" => Role::Math,
        "menu" | "ol" | "ul" => Role::List,
        "meter" => Role::Meter,
        "nav" => Role::Navigation,
        "option" => Role::Option,
        "output" => Role::Status,
        "p" => Role::Paragraph,
        "progress" => Role::ProgressBar,
        "rt" => Role::RubyAnnotation,
        "ruby" => Role::Ruby,
        "search" => Role::Search,
        "section" if can_be_named(doc, id) => Role::Region,
        "select" => {
            let size = attr(doc, id, "size").and_then(|v| v.trim().parse::<u32>().ok());
            if has_attr(doc, id, "multiple") || size.is_some_and(|s| s > 1) {
                Role::ListBox
            } else {
                Role::ComboBox
            }
        }
        "strong" => Role::Strong,
        "sub" => Role::Subscript,
        "summary" if summary_of(doc, id).is_some() => Role::Disclosure,
        "sup" => Role::Superscript,
        "svg" => Role::Image,
        "table" => Role::Table,
        "tbody" | "tfoot" | "thead" if table_role(doc, id).is_table() => Role::RowGroup,
        "td" => match table_role(doc, id) {
            Role::Grid | Role::TreeGrid => Role::GridCell,
            Role::Table => Role::Cell,
            _ => Role::Generic,
        },
        "textarea" => Role::TextBox,
        "th" if table_role(doc, id).is_table() => header_cell(doc, id),
        "time" => Role::Time,
        "tr" if table_role(doc, id).is_table() => Role::Row,
        "video" => Role::Video,
        _ => Role::Generic,
    }
}
