//! Go's fix tests (internal/fix/fix_test.go, tsconfig_test.go).

use super::*;

fn fix(src: &str) -> (String, Vec<Change>) {
    fix_source(Path::new("source.tsx"), src, None).unwrap()
}

#[test]
fn lowercase_events() {
    let src = r#"export default function Page() {
  return (
    <div>
      <button onclick={go} onchange="native()" onClick={keep}>
        <span onmouseenter={hover} onclickcapture={capture}>go</span>
      </button>
      <Widget onsave={keep} />
    </div>
  );
}
"#;
    let (out, changes) = fix(src);
    assert_eq!(changes.len(), 3, "{changes:?}");
    for want in [
        "onClick={go}",
        "onMouseEnter={hover}",
        "onClickCapture={capture}",
    ] {
        assert!(out.contains(want), "missing {want}:\n{out}");
    }
    assert!(out.contains(r#"onchange="native()""#));
    assert!(
        !out.contains("onclick={go}")
            && !out.contains("onmouseenter=")
            && !out.contains("onclickcapture=")
    );
    assert!(out.contains("onsave={keep}"));
    assert_eq!(changes[0].line, 4);
    assert_eq!(changes[0].col, 15);
    let (out2, changes2) = fix(&out);
    assert_eq!(out2, out);
    assert!(changes2.is_empty());
}

#[test]
fn safe_diagnostic_codemods() {
    let src = r#"export default function Page() {
  return (
    <div>
      <input value={v} defaultValue="x" onclick={go} />
      <input value = {v} defaultValue = "spaced" />
      <textarea value={v} defaultValue={fallback} />
      <input type="checkbox" checked={c} defaultChecked />
      <div contentEditable onChange={edit} />
      <div contentEditable onChange={edit} onInput={input} />
      <input value={undefined} defaultValue="keep" />
      <Field value={v} defaultValue="keep" onChange={edit} />
    </div>
  );
}
"#;
    let (out, changes) = fix(src);
    assert_eq!(changes.len(), 6, "{changes:?}\n{out}");
    for bad in [
        r#"value={v} defaultValue="x""#,
        r#"value = {v} defaultValue = "spaced""#,
        "spaced",
        "value={v} defaultValue={fallback}",
        "checked={c} defaultChecked",
    ] {
        assert!(!out.contains(bad), "{bad} remains:\n{out}");
    }
    assert!(out.contains("onClick={go}"));
    assert_eq!(out.matches("contentEditable onInput={edit}").count(), 1);
    assert!(out.contains("onChange={edit} onInput={input}"));
    assert!(out.contains(r#"value={undefined} defaultValue="keep""#));
    assert!(out.contains(r#"<Field value={v} defaultValue="keep" onChange={edit} />"#));
    let (out2, changes2) = fix(&out);
    assert_eq!(out2, out);
    assert!(changes2.is_empty());
}

#[test]
fn plan_with_codes_filters() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/page.tsx"),
        r#"export default function Page() { return <input value={v} defaultValue="x" onclick={go} />; }"#,
    )
    .unwrap();
    let plan = plan_with_codes(dir.path(), &["KR5005".into()]).unwrap();
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(plan.changes[0].code, CODE_VALUE_AND_DEFAULT);
    let out = &plan.files["src/page.tsx"];
    assert!(out.contains("onclick={go}"));
    assert!(!out.contains("defaultValue"));
}

#[test]
fn dry_run_and_apply() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("src/page.tsx");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let src = "export default function Page() { return <button onclick={go}>go</button>; }";
    std::fs::write(&file, src).unwrap();
    let res = run(dir.path(), false).unwrap();
    assert_eq!(res.changes.len(), 1);
    assert!(!res.applied);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), src);
    let res = run(dir.path(), true).unwrap();
    assert!(res.applied && res.changes.len() == 1);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("onClick={go}")
    );
    assert!(run(dir.path(), true).unwrap().changes.is_empty());
}

const TSCONFIG_040: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    // 0.4 ignored baseUrl for aliases
    "baseUrl": "./src",
    "paths": {
      "@/*": ["./src/*"]
    }
  },
  "include": ["src"]
}
"#;

#[test]
fn tsconfig_fix_applies_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    let ts = dir.path().join("tsconfig.json");
    std::fs::write(&ts, TSCONFIG_040).unwrap();
    let res = run(dir.path(), false).unwrap();
    assert_eq!(res.changes.len(), 1);
    assert_eq!(res.changes[0].code, CODE_TSCONFIG_BASE_URL);
    assert_eq!((res.changes[0].line, res.changes[0].col), (5, 16));
    assert_eq!(std::fs::read_to_string(&ts).unwrap(), TSCONFIG_040);
    run(dir.path(), true).unwrap();
    assert!(
        std::fs::read_to_string(&ts)
            .unwrap()
            .contains(r#""baseUrl": ".""#)
    );
    assert!(run(dir.path(), true).unwrap().changes.is_empty());
}

#[test]
fn tsconfig_fix_needs_the_target_under_the_root() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/src")).unwrap();
    std::fs::write(dir.path().join("tsconfig.json"), TSCONFIG_040).unwrap();
    assert!(fix_tsconfig(dir.path()).is_none());
}

#[test]
fn unparseable_files_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bad.tsx"), "export default function ( {").unwrap();
    let res = run(dir.path(), false).unwrap();
    assert!(res.changes.is_empty());
    assert_eq!(res.skipped.len(), 1);
    assert_eq!(res.skipped[0].file, "bad.tsx");
}
