//! Real React fixtures and the browser smoke runner, for the real React
//! island tests (the same fixtures as tests/tiers.rs).

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use crate::common::*;
use krate_bundler::AppConfig;

pub fn oracle(name: &str) -> PathBuf {
    krate_diag::paths::canonicalize(repo()
        .join("packages/react-oracle/node_modules")
        .join(name))
        .unwrap_or_else(|e| panic!("{name} is not installed (pnpm install): {e}"))
}

/// Go's realReactFixture: React, react-dom, react-reconciler and
/// fake-canvas, a renderer built on react-reconciler.
pub fn real_react(root: &Path) {
    for n in ["react", "react-dom", "react-reconciler"] {
        link_package(root, n, &oracle(n));
    }
    write(
        root,
        "node_modules/fake-canvas/package.json",
        r#"{"name":"fake-canvas","version":"1.0.0","main":"index.js","dependencies":{"react-reconciler":"^0.33.0"},"peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(root, "node_modules/fake-canvas/index.js", FAKE_CANVAS);
}

pub const FAKE_CANVAS: &str = r#"
import React from 'react';
import Reconciler from 'react-reconciler';
import { DefaultEventPriority } from 'react-reconciler/constants.js';
let priority = DefaultEventPriority;
const host = {
  supportsMutation: true, supportsPersistence: false, supportsHydration: false,
  isPrimaryRenderer: true, noTimeout: -1, scheduleTimeout: setTimeout, cancelTimeout: clearTimeout,
  supportsMicrotasks: true, scheduleMicrotask: queueMicrotask,
  createInstance(type, props) { return { type, props, children: [] }; },
  createTextInstance(text) { return { type: 'text', props: { text }, children: [] }; },
  appendInitialChild(p, c) { p.children.push(c); }, appendChild(p, c) { p.children.push(c); },
  appendChildToContainer(p, c) { p.children.push(c); },
  insertBefore(p, c, b) { p.children.splice(p.children.indexOf(b), 0, c); },
  insertInContainerBefore(p, c, b) { p.children.splice(p.children.indexOf(b), 0, c); },
  removeChild(p, c) { p.children.splice(p.children.indexOf(c), 1); },
  removeChildFromContainer(p, c) { p.children.splice(p.children.indexOf(c), 1); },
  clearContainer(p) { p.children = []; }, finalizeInitialChildren() { return false; },
  commitUpdate(i, t, o, n) { i.props = n; }, commitTextUpdate(i, o, n) { i.props = { text: n }; },
  shouldSetTextContent() { return false; }, getRootHostContext() { return {}; }, getChildHostContext(c) { return c; },
  getPublicInstance(i) { return i; }, prepareForCommit() { return null; }, resetAfterCommit(c) { c.draw(); },
  preparePortalMount() {}, detachDeletedInstance() {}, getInstanceFromNode() { return null; },
  beforeActiveInstanceBlur() {}, afterActiveInstanceBlur() {}, prepareScopeUpdate() {}, getInstanceFromScope() { return null; },
  setCurrentUpdatePriority(p) { priority = p; }, getCurrentUpdatePriority() { return priority; },
  resolveUpdatePriority() { return priority || DefaultEventPriority; },
  trackSchedulerEvent() {}, resolveEventType() { return null; }, resolveEventTimeStamp() { return -1.1; },
  shouldAttemptEagerTransition() { return false; }, requestPostPaintCallback() {},
  maySuspendCommit() { return false; }, maySuspendCommitOnUpdate() { return false; }, maySuspendCommitInSyncRender() { return false; },
  preloadInstance() { return true; }, startSuspendingCommit() {}, suspendInstance() {}, waitForCommitToBeReady() { return null; },
  NotPendingTransition: null, HostTransitionContext: React.createContext(null), resetFormInstance() {},
  bindToConsole(method, args) { return Function.prototype.bind.apply(console[method], [console].concat(args)); },
};
const reconciler = Reconciler(host);
export const Rect = 'rect';
export function Canvas({ id, width, height, children }) {
  const ref = React.useRef(null);
  const root = React.useRef(null);
  React.useEffect(() => {
    const ctx = ref.current.getContext('2d');
    const container = { children: [], draw() {
      ctx.clearRect(0, 0, width, height);
      for (const c of this.children) if (c.type === 'rect') { ctx.fillStyle = c.props.fill; ctx.fillRect(c.props.x, c.props.y, c.props.w, c.props.h); }
    } };
    root.current = reconciler.createContainer(container, 0, null, false, null, '', console.error, console.error, console.error, null);
    return () => reconciler.updateContainer(null, root.current, null, null);
  }, []);
  React.useEffect(() => { reconciler.updateContainer(children, root.current, null, null); });
  return React.createElement('canvas', { id, ref, width, height });
}
"#;

pub fn which(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The browser to run the checks in, from KRATE_BROWSER.
pub fn browser() -> Option<String> {
    std::env::var("KRATE_BROWSER")
        .ok()
        .map(|b| b.trim().to_lowercase())
        .filter(|b| !b.is_empty())
        .or_else(|| {
            (std::env::var("KRATE_REQUIRE_E2E").as_deref() == Ok("1"))
                .then(|| "chromium".to_owned())
        })
}

/// Runs scripts/smoke.mjs on the built app.
pub fn smoke(cfg: &AppConfig, browser: &str, pages: serde_json::Value) -> serde_json::Value {
    let dir = cfg.root.join(".smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    let out = dir.join("out.json");
    std::fs::write(
        &plan,
        serde_json::json!({ "root": cfg.out_dir, "browser": browser, "pages": pages }).to_string(),
    )
    .unwrap();
    let status = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/smoke.mjs"))
        .arg(&plan)
        .arg(&out)
        .status()
        .expect("node");
    assert!(status.success(), "smoke.mjs failed");
    serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap()
}

/// No errors, failed steps or hydration changes on any page.
pub fn assert_clean(r: &serde_json::Value) {
    for (path, v) in r.as_object().unwrap() {
        for key in ["errors", "failures", "created", "removed", "attrs"] {
            let empty = v
                .get(key)
                .and_then(|x| x.as_array())
                .is_none_or(|a| a.is_empty());
            assert!(empty, "{path}: {key}: {}", v[key]);
        }
    }
}
