//! A component alone on its line whose closing tag comes before a blank
//! line is one block (a CommonMark HTML block, as Go's goldmark reads it):
//! its content is the component's children, not a Markdown paragraph.

use krate_markdown::{Config, NoHost, compile, page_module};

fn module(src: &str) -> String {
    let doc = compile(src, &Config::default(), &NoHost, true);
    page_module(&doc, &Config::default(), &NoHost)
}

#[test]
fn code_children_on_their_own_lines_stay_text() {
    let out = module(
        "import { Code } from 'x';\n\n<Code title=\"t\" lang=\"javascript\">const a = 1;</Code>\n\n<Code lang=\"ts\">\nlet b: number = 2;\n</Code>\n",
    );
    assert!(
        out.contains("<Code lang=\"ts\">\nlet b: number = 2;\n</Code>"),
        "{out}"
    );
    assert!(
        out.contains("<Code title=\"t\" lang=\"javascript\">const a = 1;</Code>"),
        "{out}"
    );
    assert!(!out.contains("<p>let b"), "{out}");
}

#[test]
fn a_blank_line_inside_keeps_markdown_children() {
    let out = module("import { Card } from 'x';\n\n<Card>\n\nSome **bold** text\n\n</Card>\n");
    assert!(out.contains("<strong>bold</strong>"), "{out}");
}

#[test]
fn nested_components_of_the_same_name_close_at_the_outer_tag() {
    let out =
        module("import { Box } from 'x';\n\n<Box>\n<Box>inner</Box>\ntail\n</Box>\n\nafter\n");
    assert!(
        out.contains("<Box>\n<Box>inner</Box>\ntail\n</Box>"),
        "{out}"
    );
    assert!(out.contains("after"), "{out}");
}
