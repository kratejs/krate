//! Go host code: its bindings, its build functions and its program. These need
//! the go command, and the modules of `packages/native`.

use std::path::Path;
use std::process::Command;

use krate_diag::Diagnostic;
use krate_native::go::{Go, GoHost, Purpose, connect};
use krate_native::host::{HostCode, Kind};

use crate::common::{Files, places};
use crate::host::{app, built, overlay};

const NATIVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/native");

fn go_app(all: &[(&str, &str)]) -> Option<Files> {
    if Command::new("go").arg("version").output().is_err() {
        assert!(
            std::env::var_os("KRATE_REQUIRE_E2E").is_none(),
            "the go command is needed"
        );
        return None;
    }
    let f = app(all);
    let native = krate_diag::paths::canonicalize(NATIVE).expect("the native module");
    let go_mod = include_str!("../../../krate-shell/tests/gohost/go.mod")
        .replace("krate-shell-test-gohost", "example.com/app")
        .replace("../../../../packages/native", &format!("{native:?}"));
    f.write("go.mod", go_mod);
    f.write(
        "go.sum",
        include_str!("../../../krate-shell/tests/gohost/go.sum"),
    );
    Some(f)
}

fn try_connect(f: &Files) -> Result<(HostCode, Go, GoHost), Vec<Diagnostic>> {
    let project = f.project();
    let out = f.root().join(".krate/native");
    let mut code = built(f);
    let (go, host) = connect(&project, &mut code, &out, false)?.expect("Go host code");
    code.finish(&project, &out)?;
    Ok((code, go, host))
}

fn connected(f: &Files) -> (HostCode, Go, GoHost) {
    try_connect(f).unwrap_or_else(|e| panic!("{e:#?}"))
}

fn errors(f: &Files) -> Vec<Diagnostic> {
    match try_connect(f) {
        Ok(_) => panic!("no error"),
        Err(e) => e,
    }
}

fn same(path: &Path, golden: &str) {
    let got = std::fs::read_to_string(path).expect("written");
    assert_eq!(got, golden.replace("\r\n", "\n"), "{}", path.display());
}

const TASKS: &str = include_str!("data/go/lib/tasks.go");
const MODEL: &str = include_str!("data/go/lib/model.go");

#[test]
fn what_connects_a_go_file_to_the_ui() {
    let page = "import { List, Add, Version, Clear, Reset, Fail, Roundtrip, Echo, Shift, Walk } from '../lib/tasks.go';
import { Narrow, Pick, Watch, Ticks, Count, Titles, Latest } from '../lib/tasks.go';
export default () => <p onClick={() => [List, Add, Version, Clear, Reset, Fail, Roundtrip, Echo, Shift, Walk, Narrow, Pick, Watch, Ticks]}>{Count()}{Titles()}{Latest()}</p>;
";
    let Some(f) = go_app(&[
        ("src/lib/tasks.go", TASKS),
        ("src/lib/model.go", MODEL),
        ("src/pages/index.tsx", page),
    ]) else {
        return;
    };
    let (code, go, host) = connected(&f);
    let [glue] = &host.glue[..] else {
        panic!("{:#?}", host.glue)
    };
    assert_eq!(
        glue.import_path,
        "example.com/app/.krate/native/glue/src/lib"
    );
    let [tasks] = &host.modules[..] else {
        panic!("{:#?}", host.modules)
    };
    assert_eq!(tasks.id, "src/lib/tasks");
    assert_eq!(
        host.ids(Kind::Stream),
        ["src/lib/tasks.Ticks", "src/lib/tasks.Watch"]
    );
    assert_eq!(host.ids(Kind::Signal).len(), 3);
    assert_eq!(host.ids(Kind::Func).len(), 12);
    same(&glue.file, include_str!("data/go/glue.go.golden"));
    same(&tasks.stub, include_str!("data/go/tasks.go.js.golden"));
    same(&tasks.dts, include_str!("data/go/tasks.go.d.ts.golden"));
    let stub = overlay(&f, &code, "src/lib/tasks.go");
    assert!(
        stub.contains("} from \"../../.krate/native/app.js\";"),
        "{stub}"
    );
    let client = std::fs::read_to_string(f.root().join(".krate/native/app.js"));
    assert!(client.expect("the client").contains("export const stream"));

    // The generated package answers calls as the page makes them.
    let test = include_str!("data/go/served_test.go.txt");
    std::fs::write(glue.dir.join("served_test.go"), test).expect("written");
    let mut run = go.command();
    run.args(["test", "-count=1", "-timeout=600s", &glue.import_path]);
    let out = run.output().expect("go runs");
    let told = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{told}{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let program = f.root().join(".krate/native/app/gohost/krate-gohost");
    let to = krate_native::app::Target::default();
    let out = f.root().join(".krate/native");
    go.compile(&host, &out, &program, &to, Purpose::Develop)
        .unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(program.metadata().is_ok_and(|m| m.len() > 1 << 20));
}

#[test]
fn mistakes_in_go_host_code() {
    let page = |names: &str| {
        format!(
            "import {{ {names} }} from '../lib/a.go';\nexport default () => <p onClick={{() => [{names}]}} />;\n"
        )
    };
    let Some(f) = go_app(&[
        (
            "src/lib/a.go",
            "package lib\n\nfunc Works() int { return 1 }\n\nfunc Takes(f func()) {}\n",
        ),
        ("src/pages/index.tsx", &page("Works, Takes, Nothing")),
    ]) else {
        return;
    };
    let mut found = places(&errors(&f));
    found.sort();
    assert_eq!(
        found,
        ["KR7181 src/lib/a.go:5", "KR7183 src/pages/index.tsx:1"]
    );
    f.write("src/pages/index.tsx", page("Works"));
    f.write(
        "src/lib/a.go",
        "package lib\n\nfunc Works() int { return x }\n",
    );
    let e = errors(&f);
    assert!(
        e.iter().any(|e| e.message.contains("undefined: x")),
        "{e:#?}"
    );
    f.write(
        "src/lib/a.go",
        "package lib\n\nfunc Works() int { return 1 }\n",
    );
    connected(&f);

    f.write(
        "src/pages/index.tsx",
        "import * as a from '../lib/a.go';\nexport default () => <p>{a.Works}</p>;\n",
    );
    assert_eq!(places(&errors(&f)), ["KR7201 src/pages/index.tsx:1"]);
    f.write("src/pages/index.tsx", page("Works"));
    f.write("go.mod", "module example.com/app\n\ngo 1.26.1\n");
    assert_eq!(places(&errors(&f)), ["KR7202 go.mod:1"]);
    std::fs::remove_file(f.root().join("go.mod")).expect("removed");
    let e = errors(&f);
    assert!(e[0].message.contains("has no go.mod"), "{e:#?}");
}

#[test]
fn go_functions_that_run_while_the_app_is_built() {
    let lib = "package lib

import \"errors\"

type Post struct {
	Title string `json:\"title\"`
	Tags []string `json:\"tags\"`
}

//krate:build
func Load(name string, n int) (Post, error) {
	if n > 9 {
		return Post{}, errors.New(\"too many\")
	}
	return Post{Title: name, Tags: make([]string, n)}, nil
}

func Later() int { return 1 }
";
    let page = |call: &str| {
        format!(
            "import {{ Load, Later }} from '../lib/a.go';\nconst post = {call};\nexport default () => <p onClick={{Later}}>{{post.title}}</p>;\n"
        )
    };
    let Some(f) = go_app(&[
        ("src/lib/a.go", lib),
        ("src/pages/index.tsx", &page("Load(\"one\", 2)")),
    ]) else {
        return;
    };
    let (code, _, host) = connected(&f);
    assert_eq!(host.modules[0].build, ["Load"]);
    let index = overlay(&f, &code, "src/pages/index.tsx");
    assert!(
        index.contains("const post = ({\"title\":\"one\",\"tags\":[\"\",\"\"]});"),
        "{index}"
    );
    f.write("src/pages/index.tsx", page("Load(\"one\", 10)"));
    let e = errors(&f);
    assert_eq!(places(&e), ["KR7242 src/pages/index.tsx:2"]);
    assert!(
        e[0].message.contains("Load(\"one\",10) failed: too many"),
        "{e:#?}"
    );
    f.write("src/pages/index.tsx", page("Load(String(1), 1)"));
    assert_eq!(places(&errors(&f)), ["KR7240 src/pages/index.tsx:2"]);
}
