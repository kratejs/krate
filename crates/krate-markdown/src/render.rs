//! Markdown to HTML: CommonMark with GFM (tables, task lists,
//! strikethrough, autolinks, alerts), footnotes, definition lists, heading
//! ids, emoji shortcodes, math spans, URL safety and code fences rendered
//! through the [`Host`]'s highlighter.
//!
//! The parser is pulldown-cmark; the HTML is written here so the markup
//! is Krate's: accessible task-list checkboxes, scroll containers that are
//! focusable only when they are likely to overflow, alerts as asides.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

use crate::escape;

/// Markdown settings (the `markdown` block of krate.config.ts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// GitHub Flavored Markdown: tables, task lists, strikethrough,
    /// autolinks.
    pub gfm: bool,
    /// An `id` on every heading.
    pub heading_anchors: bool,
    /// `:::note` blocks and GFM alerts as asides.
    pub admonitions: bool,
    /// Fenced code through the host's highlighter.
    pub code_highlight: bool,
    /// `$inline$` and `$$display$$` math spans.
    pub math: bool,
    /// ```` ```mermaid ```` fences as diagrams.
    pub mermaid: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gfm: true,
            heading_anchors: true,
            admonitions: true,
            code_highlight: true,
            math: false,
            mermaid: false,
        }
    }
}

/// What the embedder provides: highlighting and URL rewriting.
pub trait Host: Sync {
    /// The highlighted token markup of `code` (without the `<pre><code>`
    /// wrapper), or None for plain escaped text. `lines` marks lines
    /// ("1,3-5").
    fn highlight(&self, code: &str, lang: &str, lines: &str) -> Option<String> {
        let _ = (code, lang, lines);
        None
    }

    /// The markup of an image whose destination is a local file, or None
    /// to write a plain `<img>` (with [`Host::url`] applied).
    fn image(&self, dest: &str, alt: &str, title: &str) -> Option<String> {
        let _ = (dest, alt, title);
        None
    }

    /// A replacement for a link or image destination (a base path, a
    /// published asset URL), or None to keep it.
    fn url(&self, dest: &str) -> Option<String> {
        let _ = dest;
        None
    }
}

/// A host that changes nothing.
pub struct NoHost;
impl Host for NoHost {}

/// A heading of a rendered document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub id: String,
    /// The visible text.
    pub text: String,
    /// The inner HTML as rendered (links, code, emphasis).
    pub html: String,
}

/// A rendered document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    pub html: String,
    pub headings: Vec<Heading>,
    /// The top-level blocks, in order (the footnotes section last).
    pub blocks: Vec<Block>,
}

/// Placeholder text an embedder put in the source (MDX tokens): the
/// renderer maps it to the visible text of headings and task labels.
pub trait PlainText {
    fn plain<'s>(&self, s: &'s str) -> std::borrow::Cow<'s, str>;
}

struct Identity;
impl PlainText for Identity {
    fn plain<'s>(&self, s: &'s str) -> std::borrow::Cow<'s, str> {
        std::borrow::Cow::Borrowed(s)
    }
}

/// Renders a Markdown body (without frontmatter).
pub fn render(src: &str, cfg: &Config, host: &dyn Host) -> Rendered {
    render_with(
        src,
        cfg,
        host,
        &Identity,
        false,
        &mut IdSet::default(),
        None,
    )
}

/// Heading ids already used in a document.
#[derive(Default)]
pub struct IdSet(HashMap<String, ()>);

impl IdSet {
    /// A unique id for `text`: its slug, then `-1`, `-2` ...
    pub fn unique(&mut self, text: &str) -> String {
        let mut base = slugify(text);
        if base.is_empty() {
            base = "heading".into();
        }
        let mut id = base.clone();
        let mut n = 1;
        while self.0.contains_key(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.0.insert(id.clone(), ());
        id
    }
}

/// Where the lines of a rendered text are in the file: its blocks get
/// `data-krate-src="<path>:<line>:1"`.
pub(crate) struct Lines<'l> {
    pub path: &'l str,
    /// The line in the file of each line of the text.
    pub lines: &'l [usize],
}

pub(crate) fn render_with(
    src: &str,
    cfg: &Config,
    host: &dyn Host,
    plain: &dyn PlainText,
    mdx: bool,
    ids: &mut IdSet,
    located: Option<&Lines<'_>>,
) -> Rendered {
    let mut opts = Options::ENABLE_FOOTNOTES | Options::ENABLE_DEFINITION_LIST;
    if cfg.gfm {
        opts |= Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_GFM;
    }
    if cfg.math {
        opts |= Options::ENABLE_MATH;
    }
    let src = if mdx {
        strip_indented_code(src)
    } else {
        src.into()
    };
    let mut sources = Vec::new();
    let events: Vec<Event<'_>> = match located {
        None => Parser::new_ext(&src, opts).collect(),
        Some(l) => {
            let ends: Vec<usize> = src.match_indices('\n').map(|(i, _)| i).collect();
            let path = escape::attr(l.path);
            Parser::new_ext(&src, opts)
                .into_offset_iter()
                .map(|(e, at)| {
                    let line = l.lines.get(ends.partition_point(|&i| i < at.start));
                    sources.push(match (&e, line) {
                        (Event::Start(t), Some(line)) if has_source(t) => {
                            format!(" data-krate-src=\"{path}:{line}:1\"")
                        }
                        _ => String::new(),
                    });
                    e
                })
                .collect()
        }
    };
    let mut w = Writer {
        cfg,
        host,
        plain,
        ids,
        events: &events,
        sources: &sources,
        out: String::with_capacity(src.len() * 2),
        headings: Vec::new(),
        footnotes: Footnotes::default(),
        table: None,
        in_link: 0,
        blocks: Vec::new(),
        list_stack: Vec::new(),
    };
    w.footnotes.number(&events);
    w.run();
    let start = w.out.len();
    w.finish_footnotes();
    if w.out.len() > start {
        w.blocks.push(Block {
            range: start..w.out.len(),
            kind: BlockKind::Other,
        });
    }
    Rendered {
        html: w.out,
        headings: w.headings,
        blocks: w.blocks,
    }
}

/// A top-level block of a rendered document: its range of the HTML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub range: std::ops::Range<usize>,
    pub kind: BlockKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockKind {
    /// A fenced code block.
    Code {
        lang: String,
        meta: String,
        code: String,
    },
    /// A GFM alert, with its aside type.
    Alert(&'static str),
    /// A paragraph of plain text only.
    Text(String),
    Other,
}

/// MDX has no indented code blocks (indentation is JSX layout there): the
/// leading spaces of lines outside fences are trimmed to three, so the
/// parser never sees one.
fn strip_indented_code(src: &str) -> std::borrow::Cow<'_, str> {
    let mut out = String::with_capacity(src.len());
    let mut fence: Option<(char, usize)> = None;
    for line in src.split_inclusive('\n') {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if let Some((ch, n)) = fence {
            let run = trimmed.chars().take_while(|c| *c == ch).count();
            if indent <= 3 && run >= n && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        let ch = trimmed.chars().next().unwrap_or(' ');
        if (ch == '`' || ch == '~') && indent <= 3 {
            let run = trimmed.chars().take_while(|c| *c == ch).count();
            if run >= 3 {
                fence = Some((ch, run));
                out.push_str(line);
                continue;
            }
        }
        if indent >= 4 && !trimmed.trim().is_empty() {
            out.push_str(&line[indent - 3..]);
        } else {
            out.push_str(line);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Footnotes: numbered in order of first reference, written at the end.
#[derive(Default)]
struct Footnotes {
    index: HashMap<String, usize>,
    defs: BTreeMap<usize, String>,
    refs: HashMap<String, usize>,
}

impl Footnotes {
    fn number(&mut self, events: &[Event<'_>]) {
        for e in events {
            if let Event::FootnoteReference(label) = e {
                let n = self.index.len() + 1;
                self.index.entry(label.to_string()).or_insert(n);
            }
        }
    }
}

struct TableState {
    alignments: Vec<Alignment>,
    cell: usize,
    in_head: bool,
}

struct Writer<'w, 'e> {
    cfg: &'w Config,
    host: &'w dyn Host,
    plain: &'w dyn PlainText,
    ids: &'w mut IdSet,
    events: &'w [Event<'e>],
    /// The source attribute of each event's element; empty without.
    sources: &'w [String],
    out: String,
    headings: Vec<Heading>,
    footnotes: Footnotes,
    table: Option<TableState>,
    in_link: usize,
    /// Top-level blocks: output range and kind.
    blocks: Vec<Block>,
    /// Whether each open list is a task list item container.
    list_stack: Vec<bool>,
}

/// Lines of code longer than this make a `<pre>` focusable and named.
const CODE_FOCUS_COLS: usize = 60;
/// Tables with at least this many columns, or a row wider than
/// TABLE_FOCUS_CHARS characters, get a focusable, named wrapper.
const TABLE_FOCUS_COLS: usize = 4;
const TABLE_FOCUS_CHARS: usize = 80;
const TABLE_LABEL_COLUMNS: usize = 3;

impl<'w> Writer<'w, '_> {
    fn run(&mut self) {
        let events = self.events;
        let mut i = 0;
        while i < events.len() {
            let start = self.out.len();
            let (end, kind) = match &events[i] {
                Event::Start(tag) => {
                    let end = matching_end(events, i);
                    let kind = match tag {
                        Tag::CodeBlock(CodeBlockKind::Fenced(info)) => {
                            let (lang, meta) = split_info(info);
                            let mut code = String::new();
                            for e in &events[i + 1..end] {
                                if let Event::Text(t) = e {
                                    code.push_str(t);
                                }
                            }
                            BlockKind::Code {
                                lang,
                                meta: meta.to_owned(),
                                code: code.trim_end_matches('\n').to_owned(),
                            }
                        }
                        Tag::BlockQuote(Some(k)) if self.cfg.admonitions => {
                            BlockKind::Alert(alert_aside_type(*k))
                        }
                        Tag::Paragraph if end == i + 2 => match &events[i + 1] {
                            Event::Text(t) => BlockKind::Text(t.trim().to_owned()),
                            _ => BlockKind::Other,
                        },
                        _ => BlockKind::Other,
                    };
                    (end + 1, kind)
                }
                _ => (i + 1, BlockKind::Other),
            };
            let mut k = i;
            while k < end {
                k = self.event(k);
            }
            if self.out.len() > start || !matches!(kind, BlockKind::Other) {
                self.blocks.push(Block {
                    range: start..self.out.len(),
                    kind,
                });
            }
            i = end;
        }
    }

    /// The source attribute of the element the event at `i` starts.
    fn source(&self, i: usize) -> &'w str {
        self.sources.get(i).map_or("", String::as_str)
    }

    /// Writes the event at `i` (and any it consumes); returns the next
    /// index.
    fn event(&mut self, i: usize) -> usize {
        let events = self.events;
        match &events[i] {
            Event::Start(tag) => return self.start(tag, i),
            Event::End(tag) => self.end(*tag),
            Event::Text(t) => self.text(t),
            Event::Code(t) => {
                self.out.push_str("<code>");
                escape::push_html(&mut self.out, t);
                self.out.push_str("</code>");
            }
            Event::InlineMath(t) => {
                self.out
                    .push_str("<span class=\"krate-math krate-math-inline\">$");
                escape::push_html(&mut self.out, t);
                self.out.push_str("$</span>");
            }
            Event::DisplayMath(t) => {
                self.out
                    .push_str("<span class=\"krate-math krate-math-block\">$$");
                escape::push_html(&mut self.out, t);
                self.out.push_str("$$</span>");
            }
            Event::Html(h) | Event::InlineHtml(h) => self.out.push_str(h),
            Event::FootnoteReference(label) => {
                let n = self
                    .footnotes
                    .index
                    .get(label.as_ref())
                    .copied()
                    .unwrap_or(0);
                let count = self.footnotes.refs.entry(label.to_string()).or_insert(0);
                *count += 1;
                let id = if *count == 1 {
                    format!("fnref-{n}")
                } else {
                    format!("fnref{}-{n}", *count)
                };
                let _ = write!(
                    self.out,
                    "<sup class=\"krate-footnote-ref\" id=\"{id}\"><a href=\"#fn-{n}\" class=\"footnote-ref\" role=\"doc-noteref\">{n}</a></sup>"
                );
            }
            Event::SoftBreak => self.out.push('\n'),
            Event::HardBreak => self.out.push_str("<br>\n"),
            Event::Rule => self.out.push_str("<hr>\n"),
            Event::TaskListMarker(checked) => self.task_marker(*checked, i),
        }
        i + 1
    }

    fn text(&mut self, t: &str) {
        let t = if t.contains(':') {
            replace_emoji(t)
        } else {
            std::borrow::Cow::Borrowed(t)
        };
        if self.cfg.gfm && self.in_link == 0 {
            linkify(&mut self.out, &t);
        } else {
            escape::push_html(&mut self.out, &t);
        }
    }

    fn start(&mut self, tag: &Tag<'_>, i: usize) -> usize {
        let at = self.source(i);
        // A block after inline text in a tight list item starts on its own
        // line (goldmark ends the item's text block with a newline).
        if is_block(tag)
            && !self.list_stack.is_empty()
            && !self.out.ends_with('\n')
            && !matches!(
                i.checked_sub(1).map(|p| &self.events[p]),
                Some(Event::Start(Tag::Item))
            )
        {
            self.out.push('\n');
        }
        match tag {
            Tag::Paragraph => {
                let _ = write!(self.out, "<p{at}>");
            }
            Tag::Heading { level, .. } => return self.heading(*level, i),
            Tag::BlockQuote(kind) => match (kind, self.cfg.admonitions) {
                (Some(k), true) => {
                    let ty = alert_aside_type(*k);
                    let _ = writeln!(
                        self.out,
                        "<div class=\"krate-aside krate-aside-{ty}\"><div class=\"krate-aside-title\">{}</div><div class=\"krate-aside-content\">",
                        aside_title(ty, "")
                    );
                }
                _ => self.out.push_str("<blockquote>\n"),
            },
            Tag::CodeBlock(kind) => return self.code_block(kind, i),
            Tag::HtmlBlock => {}
            Tag::List(Some(1)) => {
                self.list_stack.push(false);
                let _ = writeln!(self.out, "<ol{at}>");
            }
            Tag::List(Some(n)) => {
                self.list_stack.push(false);
                let _ = writeln!(self.out, "<ol start=\"{n}\"{at}>");
            }
            Tag::List(None) => {
                self.list_stack.push(false);
                let _ = writeln!(self.out, "<ul{at}>");
            }
            // A loose item's paragraphs start on a new line.
            Tag::Item => match self.events.get(i + 1) {
                Some(Event::Start(t)) if is_block(t) => {
                    let _ = writeln!(self.out, "<li{at}>");
                }
                _ => {
                    let _ = write!(self.out, "<li{at}>");
                }
            },
            Tag::FootnoteDefinition(label) => return self.footnote_definition(label, i),
            Tag::DefinitionList => self.out.push_str("<dl>\n"),
            Tag::DefinitionListTitle => self.out.push_str("<dt>"),
            Tag::DefinitionListDefinition => self.out.push_str("<dd>"),
            Tag::Table(alignments) => return self.table(alignments, i),
            Tag::TableHead => {
                if let Some(t) = &mut self.table {
                    t.in_head = true;
                    t.cell = 0;
                }
                self.out.push_str("<thead>\n<tr>\n");
            }
            Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.cell = 0;
                }
                self.out.push_str("<tr>\n");
            }
            Tag::TableCell => {
                let (head, align) = match &self.table {
                    Some(t) => (
                        t.in_head,
                        t.alignments.get(t.cell).copied().unwrap_or(Alignment::None),
                    ),
                    None => (false, Alignment::None),
                };
                self.out.push_str(if head { "<th" } else { "<td" });
                match align {
                    Alignment::Left => self.out.push_str(" style=\"text-align:left\""),
                    Alignment::Center => self.out.push_str(" style=\"text-align:center\""),
                    Alignment::Right => self.out.push_str(" style=\"text-align:right\""),
                    Alignment::None => {}
                }
                self.out.push('>');
            }
            Tag::Emphasis => self.out.push_str("<em>"),
            Tag::Strong => self.out.push_str("<strong>"),
            Tag::Strikethrough => self.out.push_str("<del>"),
            Tag::Superscript => self.out.push_str("<sup>"),
            Tag::Subscript => self.out.push_str("<sub>"),
            Tag::Link {
                dest_url, title, ..
            } => return self.link(dest_url, title, i),
            Tag::Image {
                dest_url, title, ..
            } => return self.image(dest_url, title, i),
            Tag::MetadataBlock(_) => return skip_to_end(self.events, i),
        }
        i + 1
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.out.push_str("</p>\n"),
            TagEnd::Heading(_) => {}
            TagEnd::BlockQuote(kind) => match (kind, self.cfg.admonitions) {
                (Some(_), true) => self.out.push_str("</div></div>\n"),
                _ => self.out.push_str("</blockquote>\n"),
            },
            TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_) => {}
            TagEnd::List(ordered) => {
                self.list_stack.pop();
                self.out
                    .push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
            }
            TagEnd::Item => self.out.push_str("</li>\n"),
            TagEnd::FootnoteDefinition => {}
            TagEnd::DefinitionList => self.out.push_str("</dl>\n"),
            TagEnd::DefinitionListTitle => self.out.push_str("</dt>\n"),
            TagEnd::DefinitionListDefinition => self.out.push_str("</dd>\n"),
            TagEnd::Table => {
                self.table = None;
                self.out.push_str("</tbody>\n</table>\n</div>\n");
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.in_head = false;
                }
                self.out.push_str("</tr>\n</thead>\n<tbody>\n");
            }
            TagEnd::TableRow => self.out.push_str("</tr>\n"),
            TagEnd::TableCell => {
                let head = self.table.as_ref().is_some_and(|t| t.in_head);
                self.out.push_str(if head { "</th>\n" } else { "</td>\n" });
                if let Some(t) = &mut self.table {
                    t.cell += 1;
                }
            }
            TagEnd::Emphasis => self.out.push_str("</em>"),
            TagEnd::Strong => self.out.push_str("</strong>"),
            TagEnd::Strikethrough => self.out.push_str("</del>"),
            TagEnd::Superscript => self.out.push_str("</sup>"),
            TagEnd::Subscript => self.out.push_str("</sub>"),
            TagEnd::Link => {
                self.in_link = self.in_link.saturating_sub(1);
                self.out.push_str("</a>");
            }
            TagEnd::Image => {}
        }
    }

    fn heading(&mut self, level: HeadingLevel, i: usize) -> usize {
        let end = matching_end(self.events, i);
        let text = self.plain_text(&self.events[i + 1..end]);
        let n = level as u8;
        let at = self.source(i);
        let text = collapse_ws(&self.plain.plain(&text));
        let id = if self.cfg.heading_anchors {
            let id = self.ids.unique(&text);
            let _ = write!(self.out, "<h{n} id=\"{}\"{at}>", escape::attr(&id));
            id
        } else {
            let _ = write!(self.out, "<h{n}{at}>");
            String::new()
        };
        let start = self.out.len();
        let mut k = i + 1;
        while k < end {
            k = self.event(k);
        }
        let html = self.out[start..].to_owned();
        self.headings.push(Heading {
            level: n,
            id,
            text,
            html,
        });
        let _ = writeln!(self.out, "</h{n}>");
        end + 1
    }

    /// The visible text of a run of events (alt text, heading text).
    fn plain_text(&self, events: &[Event<'_>]) -> String {
        let mut s = String::new();
        for e in events {
            match e {
                Event::Text(t) | Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                    s.push_str(t)
                }
                Event::SoftBreak | Event::HardBreak => s.push(' '),
                _ => {}
            }
        }
        s
    }

    fn task_marker(&mut self, checked: bool, i: usize) {
        if let Some(top) = self.list_stack.last_mut() {
            *top = true;
        }
        // The label is the item's own text: up to its end, the end of its
        // first paragraph or a nested list.
        let mut depth = 0usize;
        let mut k = i + 1;
        let mut label = String::new();
        while k < self.events.len() {
            match &self.events[k] {
                Event::Start(Tag::List(_)) => break,
                Event::Start(_) => depth += 1,
                Event::End(TagEnd::Item) | Event::End(TagEnd::Paragraph) if depth == 0 => break,
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Text(t) | Event::Code(t) => label.push_str(t),
                Event::SoftBreak | Event::HardBreak => label.push(' '),
                _ => {}
            }
            k += 1;
        }
        let label = collapse_ws(&self.plain.plain(&label));
        let label = if label.is_empty() {
            "Task".into()
        } else {
            label
        };
        let _ = write!(
            self.out,
            "<input{} disabled=\"\" type=\"checkbox\" aria-label=\"{}\"> ",
            if checked { " checked=\"\"" } else { "" },
            escape::attr(&label)
        );
    }

    fn code_block(&mut self, kind: &CodeBlockKind<'_>, i: usize) -> usize {
        let end = matching_end(self.events, i);
        let mut code = String::new();
        for e in &self.events[i + 1..end] {
            if let Event::Text(t) = e {
                code.push_str(t);
            }
        }
        match kind {
            CodeBlockKind::Fenced(info) => {
                let (lang, meta) = split_info(info);
                self.out
                    .push_str(&render_code(&code, &lang, meta, self.cfg, self.host));
            }
            CodeBlockKind::Indented => {
                self.out.push_str("<pre><code>");
                escape::push_html(&mut self.out, &code);
                self.out.push_str("</code></pre>\n");
            }
        }
        end + 1
    }

    fn table(&mut self, alignments: &[Alignment], i: usize) -> usize {
        let end = matching_end(self.events, i);
        // Shape: columns, widest row (characters), header texts.
        let (mut cols, mut widest) = (0usize, 0usize);
        let mut headers = Vec::new();
        let (mut row_w, mut row_n) = (0usize, 0usize);
        let mut in_head = false;
        let mut cell = String::new();
        for e in &self.events[i + 1..end] {
            match e {
                Event::Start(Tag::TableHead) => {
                    in_head = true;
                    (row_w, row_n) = (0, 0);
                }
                Event::Start(Tag::TableRow) => (row_w, row_n) = (0, 0),
                Event::Start(Tag::TableCell) => cell.clear(),
                Event::Text(t) | Event::Code(t) => cell.push_str(t),
                Event::End(TagEnd::TableCell) => {
                    let txt = cell.trim();
                    row_w += txt.chars().count();
                    row_n += 1;
                    if in_head && !txt.is_empty() {
                        headers.push(txt.to_owned());
                    }
                }
                Event::End(TagEnd::TableHead) | Event::End(TagEnd::TableRow) => {
                    cols = cols.max(row_n);
                    widest = widest.max(row_w);
                    in_head = false;
                }
                _ => {}
            }
        }
        if cols < TABLE_FOCUS_COLS && widest <= TABLE_FOCUS_CHARS {
            self.out.push_str("<div class=\"table-wrap\">\n");
        } else {
            let label = if headers.is_empty() {
                "Table".to_owned()
            } else {
                let more = if headers.len() > TABLE_LABEL_COLUMNS {
                    ", and more"
                } else {
                    ""
                };
                let shown: Vec<&str> = headers
                    .iter()
                    .take(TABLE_LABEL_COLUMNS)
                    .map(String::as_str)
                    .collect();
                format!("Table with columns {}{more}", shown.join(", "))
            };
            let _ = writeln!(
                self.out,
                "<div class=\"table-wrap\" role=\"group\" aria-label=\"{}\" tabindex=\"0\">",
                escape::attr(&label)
            );
        }
        let _ = writeln!(self.out, "<table{}>", self.source(i));
        self.table = Some(TableState {
            alignments: alignments.to_vec(),
            cell: 0,
            in_head: false,
        });
        i + 1
    }

    fn link(&mut self, dest: &str, title: &str, i: usize) -> usize {
        if !safe_url(dest) {
            // A script-capable destination keeps its label, not the link.
            let end = matching_end(self.events, i);
            let mut k = i + 1;
            while k < end {
                k = self.event(k);
            }
            return end + 1;
        }
        let dest = self.host.url(dest).unwrap_or_else(|| dest.to_owned());
        self.in_link += 1;
        let _ = write!(self.out, "<a href=\"{}\"", escape::url(&dest));
        if !title.is_empty() {
            let _ = write!(self.out, " title=\"{}\"", escape::attr(title));
        }
        self.out.push('>');
        i + 1
    }

    fn image(&mut self, dest: &str, title: &str, i: usize) -> usize {
        let end = matching_end(self.events, i);
        let alt = self.plain_text(&self.events[i + 1..end]);
        if !safe_url(dest) {
            escape::push_html(&mut self.out, &alt);
            return end + 1;
        }
        if let Some(html) = self.host.image(dest, &alt, title) {
            self.out.push_str(&html);
            return end + 1;
        }
        let dest = self.host.url(dest).unwrap_or_else(|| dest.to_owned());
        let _ = write!(
            self.out,
            "<img src=\"{}\" alt=\"{}\"",
            escape::url(&dest),
            escape::attr(&alt)
        );
        if !title.is_empty() {
            let _ = write!(self.out, " title=\"{}\"", escape::attr(title));
        }
        self.out.push('>');
        end + 1
    }

    fn footnote_definition(&mut self, label: &str, i: usize) -> usize {
        let end = matching_end(self.events, i);
        let n = self.footnotes.index.get(label).copied().unwrap_or(0);
        if n == 0 {
            return end + 1;
        }
        let saved = std::mem::take(&mut self.out);
        let mut k = i + 1;
        while k < end {
            k = self.event(k);
        }
        let body = std::mem::replace(&mut self.out, saved);
        self.footnotes.defs.insert(n, body);
        end + 1
    }

    fn finish_footnotes(&mut self) {
        if self.footnotes.defs.is_empty() {
            return;
        }
        self.out
            .push_str("<section class=\"krate-footnotes\" role=\"doc-endnotes\">\n<hr>\n<ol>\n");
        let defs = std::mem::take(&mut self.footnotes.defs);
        for (n, body) in defs {
            let back = format!(
                "&#160;<a href=\"#fnref-{n}\" class=\"krate-footnote-back\" aria-label=\"Back to reference {n}\" role=\"doc-backlink\"><span aria-hidden=\"true\">\u{21a9}</span></a>"
            );
            // The back link goes inside the last paragraph.
            let body = match body.rfind("</p>") {
                Some(p) => format!("{}{back}{}", &body[..p], &body[p..]),
                None => format!("{body}{back}"),
            };
            let _ = writeln!(self.out, "<li id=\"fn-{n}\">\n{body}</li>");
        }
        self.out.push_str("</ol>\n</section>\n");
    }
}

/// Whether a block names its source line.
fn has_source(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Paragraph | Tag::Heading { .. } | Tag::List(_) | Tag::Item | Tag::Table(_)
    )
}

/// Whether a tag is a block (not inline content).
fn is_block(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::BlockQuote(_)
            | Tag::CodeBlock(_)
            | Tag::HtmlBlock
            | Tag::List(_)
            | Tag::Table(_)
            | Tag::DefinitionList
            | Tag::FootnoteDefinition(_)
    )
}

/// The index of the `End` matching the `Start` at `i`.
fn matching_end(events: &[Event<'_>], i: usize) -> usize {
    let mut depth = 0usize;
    for (k, e) in events.iter().enumerate().skip(i) {
        match e {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    events.len() - 1
}

fn skip_to_end(events: &[Event<'_>], i: usize) -> usize {
    matching_end(events, i) + 1
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A GitHub-style anchor id: letters, digits and marks lowercased, each
/// space or hyphen one hyphen (runs kept, so "Go & API" is "go--api"),
/// other punctuation dropped.
pub fn slugify(s: &str) -> String {
    let s = escape::unescape_html(s.trim());
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || is_mark(c) {
            out.push(c);
        } else if c.is_whitespace() || c == '-' {
            out.push('-');
        }
    }
    out
}

fn is_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0E31 | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF
        | 0x302A..=0x302F | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F)
}

/// Separates a fence info string into language and meta.
pub fn split_info(info: &str) -> (String, &str) {
    let info = info.trim();
    let (lang, meta) = match info.find([' ', '\t', '{']) {
        Some(i) => (&info[..i], info[i..].trim()),
        None => (info, ""),
    };
    (escape::unescape_html(&unescape_backslashes(lang)), meta)
}

fn unescape_backslashes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&n) = chars.peek()
            && n.is_ascii_punctuation()
        {
            out.push(n);
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// `title="..."` and `{1,3-5}` of a fence's meta.
pub fn code_meta(meta: &str) -> (String, String) {
    let mut title = String::new();
    for q in ['"', '\''] {
        let pat = format!("title={q}");
        let mut search = 0;
        while let Some(p) = meta[search..].find(&pat) {
            let at = search + p;
            let boundary = at == 0 || meta[..at].ends_with(char::is_whitespace);
            let start = at + pat.len();
            if boundary && let Some(len) = meta[start..].find(q) {
                title = meta[start..start + len].to_owned();
                break;
            }
            search = at + pat.len();
        }
        if !title.is_empty() {
            break;
        }
    }
    let mut lines = String::new();
    let mut search = 0;
    while let Some(open) = meta[search..].find('{') {
        let open = search + open;
        let Some(close) = meta[open..].find('}') else {
            break;
        };
        let inner = &meta[open + 1..open + close];
        if !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_digit() || c == ',' || c == '-' || c == ' ')
        {
            lines = inner.replace(' ', "");
            break;
        }
        search = open + 1;
    }
    (title, lines)
}

fn longest_line(code: &str) -> usize {
    code.split('\n')
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
}

/// One fenced code block as HTML: highlighted when a language is given,
/// with its title as a header, focusable when it is likely to scroll.
pub fn render_code(code: &str, lang: &str, meta: &str, cfg: &Config, host: &dyn Host) -> String {
    if cfg.mermaid && lang.eq_ignore_ascii_case("mermaid") {
        return format!(
            "<pre class=\"mermaid\">{}</pre>\n",
            escape::html(code.trim_end_matches('\n'))
        );
    }
    let (title, hl) = code_meta(meta);
    let mut attrs = String::new();
    if !title.is_empty() {
        let _ = write!(attrs, " data-title=\"{}\"", escape::attr(&title));
    }
    if !hl.is_empty() {
        let _ = write!(attrs, " data-highlight-lines=\"{}\"", escape::attr(&hl));
    }
    let class = if lang.is_empty() {
        String::new()
    } else {
        format!(" class=\"language-{}\"", escape::attr(lang))
    };
    if longest_line(code) > CODE_FOCUS_COLS {
        let label = if !title.is_empty() {
            title.clone()
        } else if !lang.is_empty() {
            format!("{lang} code")
        } else {
            "Code".into()
        };
        let _ = write!(
            attrs,
            " role=\"group\" aria-label=\"{}\" tabindex=\"0\"",
            escape::attr(&label)
        );
    }
    let highlighted = (cfg.code_highlight && !lang.is_empty())
        .then(|| host.highlight(code.trim_end_matches('\n'), lang, &hl))
        .flatten();
    let pre = match highlighted {
        Some(h) => format!("<pre class=\"chroma\"{attrs}><code{class}>{h}</code></pre>\n"),
        None => format!(
            "<pre{attrs}><code{class}>{}</code></pre>\n",
            escape::attr(code)
        ),
    };
    if title.is_empty() {
        return pre;
    }
    format!(
        "<div class=\"krate-code-block\"><div class=\"krate-code-header\"><div class=\"krate-code-title\">{}</div></div>{pre}</div>\n",
        escape::html(&title)
    )
}

/// The aside type of a GFM alert.
fn alert_aside_type(kind: BlockQuoteKind) -> &'static str {
    match kind {
        BlockQuoteKind::Note | BlockQuoteKind::Important => "note",
        BlockQuoteKind::Tip => "tip",
        BlockQuoteKind::Warning => "warning",
        BlockQuoteKind::Caution => "danger",
    }
}

/// An aside's title: the one written, else the type's name.
pub fn aside_title(ty: &str, written: &str) -> String {
    let written = written.trim();
    if !written.is_empty() {
        return written.to_owned();
    }
    match ty {
        "tip" => "Tip",
        "warning" => "Warning",
        "danger" => "Danger",
        "caution" => "Caution",
        _ => "Note",
    }
    .to_owned()
}

/// Whether a destination cannot run script: no scheme, or http(s),
/// mailto, tel, ftp.
pub fn safe_url(dest: &str) -> bool {
    let decoded = escape::unescape_html(dest);
    let lower = decoded.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.starts_with("//") {
        return true;
    }
    let Some(idx) = lower.find(':') else {
        return true;
    };
    let scheme = &lower[..idx];
    if matches!(scheme, "http" | "https" | "mailto" | "tel" | "ftp") {
        return true;
    }
    !is_scheme(scheme)
}

fn is_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

const EMOJI: &[(&str, &str)] = &[
    ("+1", "\u{1F44D}"),
    ("-1", "\u{1F44E}"),
    ("arrow_left", "\u{2B05}\u{FE0F}"),
    ("arrow_right", "\u{27A1}\u{FE0F}"),
    ("book", "\u{1F4D6}"),
    ("books", "\u{1F4DA}"),
    ("bug", "\u{1F41B}"),
    ("bulb", "\u{1F4A1}"),
    ("check", "\u{2705}"),
    ("clap", "\u{1F44F}"),
    ("computer", "\u{1F4BB}"),
    ("construction", "\u{1F6A7}"),
    ("eyes", "\u{1F440}"),
    ("fire", "\u{1F525}"),
    ("gear", "\u{2699}\u{FE0F}"),
    ("globe_with_meridians", "\u{1F310}"),
    ("grin", "\u{1F601}"),
    ("hammer", "\u{1F528}"),
    ("heart", "\u{2764}\u{FE0F}"),
    ("heavy_check_mark", "\u{2714}\u{FE0F}"),
    ("information_source", "\u{2139}\u{FE0F}"),
    ("joy", "\u{1F602}"),
    ("key", "\u{1F511}"),
    ("laughing", "\u{1F606}"),
    ("link", "\u{1F517}"),
    ("lock", "\u{1F512}"),
    ("memo", "\u{1F4DD}"),
    ("package", "\u{1F4E6}"),
    ("point_left", "\u{1F448}"),
    ("point_right", "\u{1F449}"),
    ("question", "\u{2753}"),
    ("raised_hands", "\u{1F64C}"),
    ("recycle", "\u{267B}\u{FE0F}"),
    ("rocket", "\u{1F680}"),
    ("smile", "\u{1F604}"),
    ("sparkles", "\u{2728}"),
    ("star", "\u{2B50}"),
    ("tada", "\u{1F389}"),
    ("thumbsdown", "\u{1F44E}"),
    ("thumbsup", "\u{1F44D}"),
    ("warning", "\u{26A0}\u{FE0F}"),
    ("warning2", "\u{26A0}\u{FE0F}"),
    ("wave", "\u{1F44B}"),
    ("white_check_mark", "\u{2705}"),
    ("wink", "\u{1F609}"),
    ("wrench", "\u{1F527}"),
    ("x", "\u{274C}"),
    ("zap", "\u{26A1}"),
];

/// Replaces `:shortcode:` emoji.
fn replace_emoji(t: &str) -> std::borrow::Cow<'_, str> {
    let mut out = String::new();
    let mut last = 0;
    let b = t.as_bytes();
    let mut i = 0;
    let mut changed = false;
    while i < b.len() {
        if b[i] == b':' {
            let start = i + 1;
            let mut j = start;
            while j < b.len()
                && (b[j].is_ascii_lowercase()
                    || b[j].is_ascii_digit()
                    || matches!(b[j], b'_' | b'+' | b'-'))
            {
                j += 1;
            }
            if j > start
                && j < b.len()
                && b[j] == b':'
                && let Ok(k) = EMOJI.binary_search_by(|(n, _)| (*n).cmp(&t[start..j]))
            {
                out.push_str(&t[last..i]);
                out.push_str(EMOJI[k].1);
                last = j + 1;
                i = j + 1;
                changed = true;
                continue;
            }
        }
        i += 1;
    }
    if !changed {
        return std::borrow::Cow::Borrowed(t);
    }
    out.push_str(&t[last..]);
    std::borrow::Cow::Owned(out)
}

/// Writes text with GFM extended autolinks (`https://`, `http://`,
/// `ftp://`, `www.` and email addresses) as links.
fn linkify(out: &mut String, t: &str) {
    let b = t.as_bytes();
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        let boundary =
            i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b'(' | b'*' | b'_' | b'~');
        if boundary && let Some((end, href)) = autolink_at(t, i) {
            escape::push_html(out, &t[last..i]);
            let text = &t[i..end];
            let _ = write!(
                out,
                "<a href=\"{}\">{}</a>",
                escape::url(&href),
                escape::html(text)
            );
            last = end;
            i = end;
            continue;
        }
        i += 1;
    }
    escape::push_html(out, &t[last..]);
}

/// An autolink starting at `i`: its end and href.
fn autolink_at(t: &str, i: usize) -> Option<(usize, String)> {
    let rest = &t[i..];
    let lower: String = rest
        .chars()
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    let (scheme_len, prefix) = if lower.starts_with("https://") {
        (8, "")
    } else if lower.starts_with("http://") {
        (7, "")
    } else if lower.starts_with("ftp://") {
        (6, "")
    } else if lower.starts_with("www.") {
        (0, "http://")
    } else {
        return email_at(t, i);
    };
    let host_end = domain_end(rest, scheme_len)?;
    let mut end = host_end
        + rest[host_end..]
            .find(|c: char| c.is_whitespace() || c == '<')
            .unwrap_or(rest.len() - host_end);
    // Trailing punctuation is not part of the link; an unbalanced ")" is
    // not either.
    loop {
        let s = &rest[..end];
        let Some(last) = s.chars().last() else { break };
        if matches!(
            last,
            '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"'
        ) {
            end -= last.len_utf8();
        } else if last == ')' && s.matches('(').count() < s.matches(')').count() {
            end -= 1;
        } else if last == ';' {
            // An entity reference at the end: &amp; is dropped.
            if let Some(amp) = s.rfind('&')
                && s[amp + 1..s.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric())
            {
                end = amp;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    if end <= host_end.min(end) && end <= scheme_len {
        return None;
    }
    let text = &rest[..end];
    Some((i + end, format!("{prefix}{text}")))
}

/// The end of a valid domain starting at `start` (letters, digits, `-`,
/// `_`, at least one `.`, no `_` in the last two segments).
fn domain_end(s: &str, start: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut end = start;
    while end < b.len() && (b[end].is_ascii_alphanumeric() || matches!(b[end], b'-' | b'_' | b'.'))
    {
        end += 1;
    }
    let domain = s[start..end].trim_end_matches('.');
    let parts: Vec<&str> = domain.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    if parts[parts.len() - 2..].iter().any(|p| p.contains('_')) {
        return None;
    }
    Some(start + domain.len())
}

fn email_at(t: &str, i: usize) -> Option<(usize, String)> {
    let b = t.as_bytes();
    let mut j = i;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'.' | b'-' | b'_' | b'+'))
    {
        j += 1;
    }
    if j == i || j >= b.len() || b[j] != b'@' {
        return None;
    }
    let end = domain_end(t, j + 1)?;
    let last = t[..end].chars().last()?;
    if last == '-' || last == '_' {
        return None;
    }
    Some((end, format!("mailto:{}", &t[i..end])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(s: &str) -> String {
        render(s, &Config::default(), &NoHost).html
    }

    #[test]
    fn headings_get_unique_github_ids() {
        let r = render(
            "# Hello World\n\n## Go & API\n\n## Go & API\n\n### Ünïcödé `code`\n",
            &Config::default(),
            &NoHost,
        );
        let ids: Vec<&str> = r.headings.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["hello-world", "go--api", "go--api-1", "ünïcödé-code"]);
        assert!(r.html.contains("<h1 id=\"hello-world\">Hello World</h1>"));
        assert_eq!(r.headings[3].text, "Ünïcödé code");
    }

    #[test]
    fn task_list_checkboxes_are_labelled_by_their_own_text() {
        let h = md("- [x] Buy *milk*\n  - [ ] nested task\n- [ ] \n");
        assert!(
            h.contains(
                "<input checked=\"\" disabled=\"\" type=\"checkbox\" aria-label=\"Buy milk\"> "
            ),
            "{h}"
        );
        assert!(h.contains("aria-label=\"nested task\""), "{h}");
    }

    #[test]
    fn tables_alerts_and_autolinks() {
        let h = md("| a | b |\n|:--|--:|\n| 1 | 2 |\n");
        assert!(h.starts_with("<div class=\"table-wrap\">\n<table>"), "{h}");
        assert!(h.contains("<th style=\"text-align:left\">a</th>"), "{h}");
        let wide = md("| a | b | c | d | e |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n");
        assert!(
            wide.contains("aria-label=\"Table with columns a, b, c, and more\" tabindex=\"0\""),
            "{wide}"
        );
        let a = md("> [!WARNING]\n> Careful\n");
        assert!(
            a.contains("<div class=\"krate-aside krate-aside-warning\"><div class=\"krate-aside-title\">Warning</div>"),
            "{a}"
        );
        let l = md("See https://example.com/a_b. or www.krate.dev, mail me@example.com\n");
        assert!(
            l.contains("<a href=\"https://example.com/a_b\">https://example.com/a_b</a>."),
            "{l}"
        );
        assert!(
            l.contains("<a href=\"http://www.krate.dev\">www.krate.dev</a>,"),
            "{l}"
        );
        assert!(
            l.contains("<a href=\"mailto:me@example.com\">me@example.com</a>"),
            "{l}"
        );
    }

    #[test]
    fn unsafe_destinations_lose_the_link() {
        let h = md("[x](javascript:alert(1)) ![y](data:text/html,1) [ok](/a)\n");
        assert!(!h.contains("javascript"), "{h}");
        assert!(!h.contains("data:"), "{h}");
        assert!(h.contains("<a href=\"/a\">ok</a>"), "{h}");
    }

    #[test]
    fn code_fences_titles_and_mermaid() {
        let cfg = Config {
            mermaid: true,
            ..Config::default()
        };
        let h = render(
            "```ts title=\"a.ts\" {1,3-4}\nconst a = 1;\n```\n\n```mermaid\ngraph TD\n```\n",
            &cfg,
            &NoHost,
        )
        .html;
        assert!(h.contains("<div class=\"krate-code-block\"><div class=\"krate-code-header\"><div class=\"krate-code-title\">a.ts</div></div><pre data-title=\"a.ts\" data-highlight-lines=\"1,3-4\"><code class=\"language-ts\">const a = 1;\n</code></pre>"), "{h}");
        assert!(h.contains("<pre class=\"mermaid\">graph TD</pre>"), "{h}");
    }

    #[test]
    fn footnotes_emoji_and_definition_lists() {
        let h = md("Text[^n] :rocket:\n\n[^n]: The note.\n\nTerm\n: Definition\n");
        assert!(
            h.contains("<sup class=\"krate-footnote-ref\" id=\"fnref-1\"><a href=\"#fn-1\""),
            "{h}"
        );
        assert!(
            h.contains("<section class=\"krate-footnotes\" role=\"doc-endnotes\">"),
            "{h}"
        );
        assert!(
            h.contains("<li id=\"fn-1\">\n<p>The note.&#160;<a href=\"#fnref-1\""),
            "{h}"
        );
        assert!(h.contains("\u{1F680}"), "{h}");
        assert!(
            h.contains("<dl>\n<dt>Term</dt>\n<dd>Definition</dd>\n</dl>"),
            "{h}"
        );
    }

    #[test]
    fn emoji_table_is_sorted() {
        assert!(EMOJI.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
