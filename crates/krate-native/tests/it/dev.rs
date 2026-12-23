//! The host code of an app that is being developed, with a hub but no shell.

use std::collections::BTreeSet;
use std::path::PathBuf;

use krate_build::Builder;
use krate_dev::HostChanges;
use krate_dev::hub::Hub;
use krate_dev::watch::Batch;
use krate_native::app::{Build, Develop};
use krate_native::dev::Dev;

use crate::common::{Files, places};
use crate::host::app;

struct Run {
    files: Files,
    dev: Dev,
    hub: Hub,
}

const PAGE: &str = "import { greet } from '../lib/greet.host';
@host
async function number() { return 1; }
export default () => <button onClick={() => number()} title={greet}>a</button>;
";
const GREET: &str =
    "import { word } from './word';\nexport async function greet() { return word; }\n";

fn run() -> Run {
    let files = app(&[
        ("src/pages/index.tsx", PAGE),
        (
            "src/pages/plain.tsx",
            "export default () => <p>plain</p>;\n",
        ),
        ("src/lib/greet.host.ts", GREET),
        ("src/lib/word.ts", "export const word = 'one';\n"),
    ]);
    let mut builder = Builder::for_project(files.root(), files.config.clone());
    let build = Build {
        develop: Some(Develop::default()),
        ..Build::new(&builder.root, ".krate/native/dev")
    };
    let made = Dev::start(&mut builder, build);
    let (dev, _, _) = made.unwrap_or_else(|e| panic!("{e:#?}"));
    Run {
        files,
        dev,
        hub: Hub::default(),
    }
}

impl Run {
    fn bundle(&self) -> String {
        std::fs::read_to_string(self.dev.app().join("host/host.js")).expect("the bundle")
    }

    fn path(&self, file: &str) -> PathBuf {
        let root = krate_diag::paths::canonicalize(self.files.root()).expect("the root");
        krate_diag::paths::native(root.join(file))
    }

    /// Writes a file and gives what is left to do for the UI, or the errors.
    fn edit(&self, file: &str, text: &str) -> Result<BTreeSet<PathBuf>, Vec<String>> {
        self.files.write(file, text);
        let batch = Batch {
            paths: [self.path(file)].into(),
            rescan: false,
        };
        self.dev.changed(&batch, &self.hub).map_err(|e| places(&e))
    }
}

#[test]
fn edits_go_to_the_host_code_to_the_ui_or_to_both() {
    let run = run();
    let none = || Ok(BTreeSet::new());
    let one = |file: &str| Ok(BTreeSet::from([run.path(file)]));
    assert!(run.dev.manifest().debug && run.dev.app().join("dist").is_dir());
    assert!(run.bundle().contains("\"one\"") || run.bundle().contains("'one'"));

    // A module that only host code imports is no change for the pages.
    let word = run.edit("src/lib/word.ts", "export const word = 'two';\n");
    assert_eq!(word, one("src/lib/word.ts"), "no page has read it");
    assert!(run.bundle().contains("two"));
    // A new body of a host function leaves the stubs as they are.
    let body = GREET.replace("return word", "return word + '!'");
    assert_eq!(run.edit("src/lib/greet.host.ts", &body), none());
    assert!(run.bundle().contains('!'));
    let inline = PAGE.replace("return 1", "return 42");
    assert_eq!(run.edit("src/pages/index.tsx", &inline), none());
    assert!(run.bundle().contains("42"));
    // Markup next to host code.
    let markup = inline.replace(">a<", ">b<");
    assert_eq!(
        run.edit("src/pages/index.tsx", &markup),
        one("src/pages/index.tsx")
    );
    let plain = "export default () => <p>other</p>;\n";
    assert_eq!(
        run.edit("src/pages/plain.tsx", plain),
        one("src/pages/plain.tsx")
    );
    assert_eq!(run.edit("src/styles/a.css", "a{}"), one("src/styles/a.css"));
    // Another function to call is a change for both.
    let more = format!("{body}export async function part() {{ return 2; }}\n");
    let stub = run.edit("src/lib/greet.host.ts", &more);
    assert_eq!(stub, one("src/lib/greet.host.ts"), "its stub has one more");
    let page = markup
        .replace("{ greet }", "{ greet, part }")
        .replace("title={greet}", "title={part}");
    let both = run.edit("src/pages/index.tsx", &page).expect("built");
    assert!(both.contains(&run.path("src/pages/index.tsx")), "{both:?}");
    assert!(run.bundle().contains("part"));
}

#[test]
fn broken_host_code_leaves_the_last_one() {
    let run = run();
    let before = run.bundle();
    let errors = run.edit(
        "src/pages/index.tsx",
        &PAGE.replace("{ greet }", "{ greet, gone }"),
    );
    assert_eq!(errors, Err(vec!["KR7195 src/pages/index.tsx:1".into()]));
    assert_eq!(run.bundle(), before);
    assert!(run.edit("src/pages/index.tsx", PAGE).is_ok());
}

/// The lines of the inspector become commands of the control channel.
#[test]
fn commands_of_the_inspector() {
    use krate_native::dev::inspect::{Ask, Inspector};
    let mut inspector = Inspector::default();
    let Ask::Text(command) = inspector.read("inspect  .a > b[title=\"x y\"] ") else {
        panic!("a query");
    };
    // One line, whatever the script has, and the selector as a literal.
    assert!(command.starts_with("query @json \"") && !command.contains('\n'));
    let script: String =
        serde_json::from_str(&command["query @json ".len()..]).expect("a JSON string");
    assert!(
        script.contains(r#"find(".a > b[title=\"x y\"]")"#),
        "{script}"
    );
    assert!(matches!(inspector.read("view w2"), Ask::Say(_)));
    let Ask::Text(command) = inspector.read("tree") else {
        panic!("a query");
    };
    assert!(command.starts_with("query-in w2 @json "), "{command}");
    assert_eq!(inspector.read("views"), Ask::Raw("views".into()));
    for unknown in ["inspect", "frob"] {
        let Ask::Say(said) = inspector.read(unknown) else {
            panic!("{unknown}");
        };
        assert!(said.contains("type help"), "{said}");
    }
}
