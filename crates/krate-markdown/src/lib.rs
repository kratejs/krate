//! Krate's Markdown and MDX compiler.
//!
//! ```text
//! frontmatter  the YAML subset between --- lines, and its checks
//! render       Markdown (pulldown-cmark, GFM) to Krate's HTML: heading
//!              ids, task-list labels, alerts, tables, footnotes, code
//!              fences through the host's highlighter
//! mdx          ESM, directives, JSX and expressions around the Markdown:
//!              segments, static HTML and page modules (TSX)
//! ```
//!
//! Parser choice: pulldown-cmark (CommonMark, GFM tables, task lists,
//! strikethrough, alerts, footnotes, definition lists, math) over comrak:
//! its event stream makes Krate's markup a small writer instead of an AST
//! rewrite, it is the faster of the two and adds no dependencies beyond
//! bitflags and memchr. GFM autolinks (`www.`, bare URLs, emails), which
//! pulldown-cmark leaves out, are added by the writer. MDX is not part of
//! either parser; it is handled here, around the Markdown.
//!
//! Everything is pure: no file access, no global state. Hosts (the build)
//! supply highlighting and URL rewriting through [`Host`].

pub mod escape;
pub mod frontmatter;
pub mod mdx;
pub mod render;
pub mod source;

pub use frontmatter::{Map, Value};
pub use mdx::{Diagnostic, Document, Segment, compile, compile_located, page_module};
pub use render::{Config, Heading, Host, NoHost, Rendered, render, slugify};
