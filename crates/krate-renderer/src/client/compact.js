// The compact runtime: "krate:client" and "krate:runtime" for a site whose
// code only uses state, derived values, effects, conditions, keyed lists,
// events, form fields and refs. The build links it instead of prelude.js and
// the runtime's signal, dom, list and effects modules when it can show that
// nothing else is used (see the bundler's compact.rs); anything it does not
// have is not exported here, so such a site gets the whole runtime.
//
// It does what those modules do, with less machinery: every element is a
// description until it is placed, and what a place creates belongs to a scope
// (a list of disposers) that ends with it, so removed nodes need no walk.
// Events, form fields and refs are the runtime's own modules.
//
// Changes here have to agree with signal.ts, dom.ts, list.ts and prelude.js:
// the browser differential runs its fixtures on both.

import { krateControl, krateEventRoot, krateMountFields, krateMuteEvents, krateOn, krateSetControl } from 'krate:dist/events.js';
import { krateAttachRef, krateRefsBatch, krateSetRef } from 'krate:dist/refs.js';
import { withBase } from 'krate:dist/base-path.js';
import { LINK_OPTIONS, linkMarks, linkRoute } from 'krate:dist/link.js';
import { readDurableState, readPersisted, resolvePersist, subscribePersist, writePersisted } from 'krate:dist/storage.js';

export { createResource } from 'krate:dist/resource.js';

// The build turns off what no code uses.
const STYLES = true;
const EFFECTS = true;
const FIELDS = true;
const REFS = true;
const URLS = true;
const LINKS = true;

// Scopes.

let scope = null;

const own = (fn) => {
  if (scope) {
    if (scope.dead) fn();
    else scope.push(fn);
  }
};

function within(at, fn) {
  const prev = scope;
  scope = at;
  try {
    return fn();
  } finally {
    scope = prev;
  }
}

// Every cleanup runs, also when one throws; the first error counts.
function end(list) {
  let failed;
  for (const fn of list.splice(0)) {
    try {
      fn();
    } catch (error) {
      if (failed) console.error(error);
      else failed = { error };
    }
  }
  if (failed) throw failed.error;
}

// A scope; `comp` is the component instance it is in.
function bag(comp = scope && scope.comp) {
  const at = [];
  at.comp = comp;
  // What is provided there: see `provide`.
  at.given = scope && scope.given;
  return at;
}

function scoped(fn, comp) {
  const at = bag(comp);
  within(at, fn);
  return () => {
    at.dead = true;
    end(at);
  };
}

export const onCleanup = own;

// Signals (signal.ts has the reasons for the order of things).

let observer = null;
let host = null;
let rendering = 0;
let clock = 0;
let pending = [];
const changed = new Set();
// For effects: the commit whose state is read, the last one, the ones still
// needed, and the signals with values of earlier ones.
let seen = null;
let epoch = 0;
const needed = new Set();
const pasts = new Set();

const node = (fn) => ({ fn, host, checked: -1, sources: new Set(), cleanups: bag(), queued: false, rerun: false, running: false });

function observe(e, fn) {
  const prev = observer;
  observer = e;
  try {
    return fn();
  } finally {
    observer = prev;
  }
}

export const untrack = (fn) => observe(null, fn);

function hosted(e, fn) {
  const prev = host;
  host = e;
  try {
    return fn();
  } finally {
    host = prev;
  }
}

function render(fn) {
  rendering++;
  try {
    return readAt(null, fn);
  } finally {
    rendering--;
  }
}

function readAt(at, fn) {
  const prev = seen;
  seen = at;
  try {
    return fn();
  } finally {
    seen = prev;
  }
}

function track(subs) {
  if (observer) {
    subs.add(observer);
    observer.sources.add(subs);
  }
}

function unsubscribe(e) {
  for (const subs of e.sources) subs.delete(e);
  e.sources.clear();
}

function drop(e) {
  e.disposed = true;
  e.queued = e.rerun = false;
  unsubscribe(e);
  end(e.cleanups);
}

function settleSources(e) {
  if (e.checked === clock) return;
  e.checked = clock;
  for (const source of e.sources) {
    if (e.queued) return;
    if (source.pull) source.pull();
  }
}

function notify(subs, state = !!later) {
  for (const e of subs) {
    if (e.mark) e.mark(state);
    else if (e.running) e.rerun = true;
    else if (!e.queued) {
      e.queued = true;
      pending.push(e);
    }
  }
  if (pending.length || state) schedule(state);
}

// What useState gives createSignal: outside of a render its value is the
// one of the last commit.
export const krateHookState = { react: true };

export function createSignal(value, options) {
  if (options && options.persist) return persisted(value, options);
  const state = options && options.react;
  const subs = new Set();
  let committed = value;
  let past;
  const prune = (min) => {
    while (past.length > 1 && past[1][0] <= min) past.shift();
    if (past.length < 2) {
      past = null;
      pasts.delete(prune);
    }
  };
  const commit = () => {
    if (EFFECTS && (past || needed.size) && !Object.is(committed, value)) {
      (past ||= [[0, committed]]).push([epoch, value]);
      pasts.add(prune);
    }
    committed = value;
  };
  return [
    () => {
      track(subs);
      if (EFFECTS && seen !== null && past) return (past.findLast((p) => p[0] <= seen) || past[0])[1];
      return state && !rendering ? committed : value;
    },
    (next) => {
      if (typeof next === 'function') next = next(value);
      if (Object.is(next, value)) return;
      value = next;
      if (state) changed.add(commit);
      notify(subs, state || undefined);
    },
  ];
}

/** A signal that the browser's storage keeps. */
function persisted(value, options) {
  const p = resolvePersist(options.persist);
  const durable = readDurableState(p.key, p.deserialize);
  const found = durable.found ? durable : readPersisted(p);
  const [get, set] = createSignal(found.found ? found.value : value, { react: options.react });
  if (p.sync) {
    own(subscribePersist(p, (raw) => {
      if (raw === null) return;
      try {
        const v = p.deserialize(raw);
        set(() => v);
      } catch {
        // Another version of the page wrote it.
      }
    }));
  }
  return [get, (next) => set((prev) => {
    const v = typeof next === 'function' ? next(prev) : next;
    if (!Object.is(v, prev)) writePersisted(p, v);
    return v;
  })];
}

// The state of CSS signals. A style sheet does what these say.

const marks = (o) => {
  for (const kind of ['trigger', 'panel', 'close']) o[kind] = (value) => ({ 'data-krate-scope': kind, value });
  return o;
};

export function createCSSChoice(value) {
  const o = marks(createSignal(value));
  const [get] = o;
  o.current = get;
  o.is = (v) => get() === v;
  o.on = () => !!get();
  o.off = () => !get();
  return o;
}
export const createCSSToggle = createCSSChoice;
export const createCSSGroup = createCSSChoice;
export const createCSSRange = createCSSChoice;

export function createCSSFlags(names) {
  const all = {};
  for (const name of names) all[name] = createSignal(false)[0];
  const o = marks([all, () => {}]);
  o.is = (name) => all[name]?.() ?? false;
  return o;
}

/** useSyncExternalStore */
export function createExternalStore(subscribe, read) {
  let value = read();
  if (!Object.is(value, read())) {
    console.error('[krate] The result of getSnapshot should be cached to avoid an infinite loop');
  }
  const [get, set] = createSignal(value);
  const check = () => {
    const next = read();
    if (Object.is(next, value)) return;
    value = next;
    set(() => next);
  };
  const stop = subscribe(check);
  check();
  own(() => typeof stop === 'function' && stop());
  return get;
}

function compute(e, fn) {
  unsubscribe(e);
  e.queued = false;
  try {
    return hosted(e, () => observe(e, () => within(e.cleanups, fn)));
  } catch (err) {
    e.queued = true;
    throw err;
  }
}

export function createMemo(fn) {
  let value;
  const subs = new Set();
  const e = node(() => {
    if (!e.queued) settleSources(e);
    if (!e.queued) return;
    end(e.cleanups);
    const next = compute(e, fn);
    if (!Object.is(next, value)) {
      value = next;
      notify(subs);
    }
  });
  subs.pull = e.fn;
  e.queued = true;
  e.mark = () => {
    if (!e.queued) {
      clock++;
      e.queued = true;
    }
    if (!e.rerun) {
      e.rerun = true;
      pending.push(e);
    }
  };
  render(e.fn);
  own(() => drop(e));
  return () => {
    e.fn();
    track(subs);
    return value;
  };
}

const derived = /* @__PURE__ */ new WeakSet();

/** What a custom hook gave, as a getter. */
export const krateHook = (v) => (typeof v === 'function' && derived.has(v) ? v : () => v);

/** A value of a render, worked out when it is read. */
export function krateDerived(fn, triggers) {
  let value;
  const subs = new Set();
  const e = node();
  e.queued = true;
  e.mark = (state) => {
    if (e.queued) return;
    e.queued = true;
    clock++;
    if (subs.size) notify(subs, state);
  };
  subs.pull = () => settleSources(e);
  own(() => drop(e));
  const get = () => {
    try {
      settleSources(e);
    } finally {
      track(subs);
    }
    if (e.disposed || (!rendering && changed.size) || (seen !== null && pasts.size)) return untrack(fn);
    if (e.queued) {
      value = compute(e, () => {
        if (triggers) triggers();
        return fn();
      });
    }
    return value;
  };
  derived.add(get);
  return get;
}

export function createReducer(reducer, value, init, options) {
  const [get, set] = createSignal(typeof init === 'function' ? init(value) : value, options);
  return [get, (action) => set((prev) => reducer(prev, action))];
}

const sameDeps = (a, b) => a.length === b.length && a.every((v, i) => Object.is(v, b[i]));

export function createMemoDeps(fn, deps) {
  let prev;
  let value;
  return () => {
    const next = [...(deps() || [])];
    if (!prev || !sameDeps(prev, next)) {
      prev = next;
      value = untrack(fn);
    }
    return value;
  };
}

export function callbackDeps(build, deps) {
  const read = createMemoDeps(build, deps);
  createEffect(() => { read(); });
  return read;
}

/** What a render depends on, for code that asks before its last hook ran. */
export function krateRenderDeps(read) {
  let waiting = new Set();
  const deps = () => {
    if (!waiting) return read();
    if (observer && !observer.disposed) waiting.add(observer);
    return [];
  };
  deps.ready = () => {
    const all = waiting;
    waiting = null;
    for (const e of all || []) if (!e.disposed) observe(e, read);
  };
  return deps;
}

/** What an effect without dependencies depends on: a component's props. */
export function krateDepsOf(v) {
  const proto = v && typeof v === 'object' ? Object.getPrototypeOf(v) : 0;
  return proto === null || proto === Object.prototype
    ? Object.keys(v).filter((k) => k !== 'children').map((k) => v[k])
    : [v];
}

export const createEffectEvent = (fn) => function (...args) {
  return untrack(() => fn.apply(this, args));
};

function run(e) {
  e.running = true;
  try {
    end(e.cleanups);
    unsubscribe(e);
    const undo = render(() => hosted(e, () => observe(e, () => within(e.cleanups, e.fn))));
    if (typeof undo === 'function') e.cleanups.push(undo);
  } finally {
    e.running = false;
  }
}

let later = 0;

/** Writes that wait for the next task, as in a transition. */
export function krateTransitionWrites(fn) {
  later++;
  try {
    return fn();
  } finally {
    later--;
  }
}

export function createEffect(fn) {
  const e = node(fn);
  const dispose = () => drop(e);
  run(e);
  own(dispose);
  return dispose;
}

export function onMount(fn) {
  const at = scope;
  const e = host;
  queueMicrotask(() => {
    if (!at || !at.dead) hosted(e, () => within(at, () => untrack(fn)));
  });
}

// 0: none, 1: microtask, 2: later task.
let mode = 0;
let token = 0;
let discrete = 0;
let flushing = 0;
let committing = 0;
let sync = false;

const DISCRETE = /* @__PURE__ */ new Set(
  ('auxclick beforeinput blur cancel change click close compositionend compositionstart compositionupdate ' +
    'contextmenu copy cut dblclick dragend dragstart drop focusin focusout input invalid keydown keypress keyup ' +
    'mousedown mouseup paste pause play pointercancel pointerdown pointerup ratechange reset resize seeked ' +
    'select submit touchcancel touchend touchstart volumechange focus').split(' '),
);

function schedule(state) {
  const now = discrete || (window.event && DISCRETE.has(window.event.type));
  if (now) sync = true;
  const micro = !state || rendering || committing || now;
  if (mode === 1 || (!micro && mode)) return;
  const mine = ++token;
  const go = () => mine === token && flush();
  if (micro) {
    mode = 1;
    queueMicrotask(go);
  } else {
    mode = 2;
    setTimeout(go);
  }
}

// What an effect lives in runs before it, outermost first.
function settleHosts(e, fail) {
  const outer = e.host;
  if (!outer) return;
  settleHosts(outer, fail);
  try {
    if (!outer.queued) settleSources(outer);
    if (outer.mark && outer.queued && outer.fn) outer.fn();
  } catch {
    // The memo is in the queue itself and reports it.
  }
  if (!outer.mark) step(outer, fail);
}

function step(e, fail) {
  for (let again = false; e.mark ? e.rerun : e.queued; again = true) {
    settleHosts(e, fail);
    if (e.disposed || !(e.mark ? e.rerun : e.queued)) return;
    e.rerun = false;
    if (!e.mark) e.queued = false;
    try {
      if (e.mark) e.fn();
      else run(e);
    } catch (err) {
      fail(err);
    }
    if (again || e.mark) return;
    if (e.rerun && !e.disposed) e.queued = true;
  }
}

function flush() {
  let failed;
  const fail = (error) => {
    if (failed) console.error(error);
    else failed = { error };
  };
  if (EFFECTS) flushPassive();
  flushing++;
  hosted(null, () => {
    for (let pass = 0; pending.length; pass++) {
      const effects = pending;
      pending = [];
      if (pass > 99) {
        for (const e of effects) e.queued = e.rerun = false;
        fail(new Error('Maximum update depth exceeded'));
      } else render(() => effects.forEach((e) => step(e, fail)));
    }
  });
  flushing--;
  mode = 0;
  token++;
  try {
    commit();
  } catch (err) {
    fail(err);
  }
  if (failed) throw failed.error;
}

function commit() {
  if (changed.size) epoch++;
  for (const fn of changed) fn();
  changed.clear();
  // In Firefox this takes the focus from a button that was disabled.
  void document.activeElement;
  if (EFFECTS) hosted(null, commitEffects);
}

export function krateFlushSync() {
  if (pending.length) flush();
  else commit();
}

export function krateRunEvent(type, last, fn) {
  if (!DISCRETE.has(type)) return fn();
  discrete++;
  try {
    fn();
  } finally {
    if (!--discrete && last && !flushing && !committing && (pending.length || sync)) krateFlushSync();
  }
}

// React's effects (effects.ts): run after a commit when what they depend on
// has changed, children before parents; passive ones after the next paint.

const dirty = new Set();
let committed = false;
let timer = false;
let port;
let cleanups = [];
let setups = [];
let nested = 0;
let updated = false;

export const guard = (fn) => fn;
export const layoutEffect = guard;

export function createEffectDeps(fn, deps, phase) {
  const hook = { fn, phase, comp: scope.comp };
  let prev;
  hook.comp.hooks.push(hook);
  own(() => {
    hook.dead = true;
    dirty.delete(hook);
    undo(hook);
  });
  createEffect(() => {
    const value = deps && deps();
    const next = deps && value == null ? null : [...(value || [])];
    if (prev && next && sameDeps(prev, next)) return;
    prev = next;
    dirty.add(hook);
    if (committed) return;
    committed = true;
    queueMicrotask(() => {
      if (mode || pending.length) return;
      flushPassive();
      commit();
    });
  });
}

// Runs the cleanup of the last setup: now, or with the passive ones.
function undo(hook) {
  const fn = hook.undo;
  hook.undo = null;
  if (!fn) return;
  if (hook.phase === 'passive') {
    cleanups.push(fn);
    passive();
  } else fn();
}

// A setup and its cleanup see the state of the commit they belong to.
function setup(hook, at = { epoch }) {
  if (hook.dead) return;
  const idle = !mode;
  const fn = readAt(at.epoch, () => untrack(hook.fn));
  if (typeof fn === 'function') {
    needed.add(at);
    hook.undo = () => {
      try {
        readAt(at.epoch, () => untrack(fn));
      } finally {
        needed.delete(at);
      }
    };
  }
  if (hook.phase !== 'passive' && idle && mode) updated = true;
}

function commitEffects() {
  committed = false;
  const now = sync;
  sync = false;
  nested = updated ? nested + 1 : 0;
  updated = false;
  if (nested > 50) {
    nested = 0;
    dirty.clear();
    throw new Error('Maximum update depth exceeded');
  }
  const order = [];
  if (dirty.size) {
    const visit = (comp) => {
      comp.kids.forEach(visit);
      order.push(comp.hooks.filter((x) => dirty.has(x)));
    };
    visit(TOP);
    dirty.clear();
  }
  const errors = [];
  committing++;
  for (const hooks of order) {
    for (const x of hooks) {
      if (x.phase === 'insertion') attempt(errors, () => {
        undo(x);
        setup(x);
      });
    }
    for (const x of hooks) if (x.phase === 'layout') attempt(errors, () => undo(x));
  }
  const all = order.flat();
  for (const x of all) if (x.phase === 'layout') attempt(errors, () => setup(x));
  for (const x of all) {
    if (x.phase === 'passive') {
      undo(x);
      const at = { epoch };
      setups.push(() => setup(x, at));
      passive();
    }
  }
  if (now) attempt(errors, flushPassive);
  committing--;
  if (pasts.size) {
    const min = Math.min(epoch, ...[...needed].map((at) => at.epoch));
    for (const prune of pasts) prune(min);
  }
  if (errors.length) throw errors[0];
}

function attempt(errors, fn) {
  try {
    fn();
  } catch (err) {
    if (errors.push(err) > 1) console.error(err);
  }
}

function passive() {
  if (timer) return;
  timer = true;
  if (!port) {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => timer && flushPassive();
    port = channel.port2;
  }
  port.postMessage(0);
}

function flushPassive() {
  timer = false;
  const errors = [];
  committing++;
  while (cleanups.length || setups.length) {
    const before = cleanups;
    const after = setups;
    cleanups = [];
    setups = [];
    for (const fn of [...before, ...after]) attempt(errors, fn);
  }
  committing--;
  timer = false;
  if (errors.length) throw errors[0];
}

// The component instances, for the order of their effects.
const TOP = { kids: [], hooks: [] };

function instance(fn) {
  if (!EFFECTS) return fn();
  const up = (scope && scope.comp) || TOP;
  const comp = { kids: [], hooks: [] };
  up.kids.push(comp);
  const done = scoped(fn, comp);
  own(() => {
    up.kids.splice(up.kids.indexOf(comp), 1);
    done();
  });
}

// What refs.js asks of signal.js.
export const createRoot = (fn) => {
  const at = bag();
  within(at, () => untrack(() => fn(() => {
    at.dead = true;
    end(at);
  })));
};
export const currentBoundaryOwner = () => null;
export const routeOwnerError = () => false;
export const krateGetOwner = () => scope;
export const krateSetOwner = (at) => {
  const prev = scope;
  // refs.js sets none before it makes a root, and the root is its scope.
  if (at === null || !scope || scope.dead) scope = at;
  return prev;
};
export const krateHosted = (fn) => {
  const at = host;
  return (...args) => hosted(at, () => fn(...args));
};

// Elements: descriptions until they are placed at a cursor, which binds
// them to the nodes that are there or makes new ones.

const MARK = Symbol('marker');
const SVG = 'http://www.w3.org/2000/svg';

export const h = (tag, props, ...children) => ({
  tag,
  props,
  children,
});

/** A component element: it runs where it is placed. */
export function el(type, props) {
  props ||= {};
  return typeof type === 'string' ? h(type, props, props.children) : {
    type,
    props,
    place(c) {
      instance(() => place((type.__kplain || type)(props), c));
    },
  };
}

const isText = (v) => /^(str|num|big)/.test(typeof v);

// Comments are not part of what was rendered, except the ones around the
// markup of a build plugin, which stays.
function skip(c) {
  while (c.next && c.next !== c.end && c.next.nodeType === 8) {
    if (c.next.data === 'krate:plugin') c.next = afterPlugin(c.next, c.end);
    else c.next = c.next.nextSibling;
  }
}

function afterPlugin(n, end) {
  while (n && n !== end && n.data !== '/krate:plugin') n = n.nextSibling;
  return n && n !== end ? n.nextSibling : n;
}

function insertAt(c, n) {
  if (c.next && c.next.parentNode !== c.parent) c.next = null;
  c.parent.insertBefore(n, c.next);
  return n;
}

function claim(c, text) {
  skip(c);
  const n = c.next;
  if (text && n && n !== c.end && n.nodeType === 3) {
    if (n.data.length > text.length && n.data.startsWith(text)) n.splitText(text.length);
    else if (n.data !== text) n.data = text;
    c.next = n.nextSibling;
    return n;
  }
  return insertAt(c, document.createTextNode(text));
}

function removeRest(c, end) {
  let n = c.next;
  while (n && n !== end) {
    if (n.data === 'krate:plugin' && n.nodeType === 8) {
      n = afterPlugin(n, end);
      continue;
    }
    const next = n.nextSibling;
    n.remove();
    n = next;
  }
  c.next = end;
}

function place(v, c) {
  if (v == null || typeof v === 'boolean') return;
  if (Array.isArray(v)) for (const x of v) place(x, c);
  else if (typeof v === 'function') place(dyn(v), c);
  else if (v.place) v.place(c);
  else if (v.tag) element(v, c);
  else if (v instanceof Node) insertAt(c, v);
  else claim(c, String(v));
}

function element({ tag, props, children, then }, c) {
  skip(c);
  let n = c.next;
  const found = n && n !== c.end && n.nodeType === 1 && n.localName.toLowerCase() === tag.toLowerCase();
  if (found) {
    c.next = n.nextSibling;
    for (const { name } of [...n.attributes]) if (/^on[a-z]/i.test(name)) n.removeAttribute(name);
  } else {
    // A fragment knows the element it goes into.
    const p = c.parent.into || c.parent;
    n = tag === 'svg' || (p.namespaceURI === SVG && p.localName !== 'foreignObject')
      ? document.createElementNS(SVG, tag)
      : document.createElement(tag);
  }
  const html = props && props.dangerouslySetInnerHTML;
  if (props) apply(n, props, false);
  if (html) {
    if (!found && html.__html != null) n.innerHTML = html.__html;
  } else if (tag !== 'noscript' && (tag !== 'textarea' || children.length)) {
    const inner = { parent: n, next: n.firstChild };
    place(children, inner);
    removeRest(inner, null);
  }
  if (props) apply(n, props, true);
  if (then) then(n);
  if (!found) insertAt(c, n);
}

// A ref and the value of a select need the children.
function apply(n, props, late) {
  for (const key in props) {
    if (((REFS && key === 'ref') || (FIELDS && /^(v|defaultV)alue$/.test(key) && n.localName === 'select')) !== late) continue;
    const v = props[key];
    if (LINKS && key === 'href' && marked(props)) createEffect(() => setLink(n, init(v)));
    else if (typeof v !== 'function' || key === 'ref' || /^on[a-z]/i.test(key)) setAttr(n, key, v);
    else if (FIELDS && (key === 'value' || key === 'checked')) own(krateControl(n, key, v));
    else createEffect(() => setAttr(n, key, v()));
  }
}

const marked = (props) => ('data-krate-link' in props || 'data-krate-external' in props) && !('data-krate-no-base' in props);

// The router, once it is there, marks the link of the page that is shown.
function setLink(n, v) {
  setAttr(n, 'href', typeof v === 'string' ? withBase(v) : v);
  globalThis[Symbol.for('krate.router')]?.mark?.(n);
}

function setAttr(n, key, v) {
  if (key === 'class' || key === 'className') {
    const next = v == null || v === false ? '' : String(v);
    if (n.getAttribute('class') !== next && (next || typeof v === 'string' || n.hasAttribute('class'))) n.setAttribute('class', next);
  } else if (STYLES && key === 'style' && typeof v !== 'string') {
    applyStyle(n, v);
  } else if (/^on[a-z]/i.test(key)) {
    krateOn(n, key, v);
  } else if (FIELDS && /^(value|checked|selected|defaultValue|defaultChecked)$/.test(key)) {
    krateSetControl(n, key, v);
  } else if (REFS && key === 'ref') {
    own(krateAttachRef(n, v, undefined, 'now'));
  } else if (!/^(key|children|dangerouslySetInnerHTML)$/.test(key)) {
    const name = key === 'htmlFor' ? 'for' : key;
    const words = /^(aria|data)-/.test(name);
    if (v == null || typeof v === 'function' || typeof v === 'symbol' || (v === false && !words)) n.removeAttribute(name);
    else {
      v = v === true && !words ? '' : safe(name, String(v));
      if (n.getAttribute(name) !== v) n.setAttribute(name, v);
    }
  }
}

// slots.ts: React blocks these too.
// eslint-disable-next-line no-control-regex
const JS_URL = /^[\u0000-\u001F ]*j[\r\n\t]*a[\r\n\t]*v[\r\n\t]*a[\r\n\t]*s[\r\n\t]*c[\r\n\t]*r[\r\n\t]*i[\r\n\t]*p[\r\n\t]*t[\r\n\t]*:/i;
const safe = (name, v) => URLS && /^(href|src|(form)?action|xlink:href)$/i.test(name) && JS_URL.test(v)
  ? "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')"
  : v;

const styles = /* @__PURE__ */ new WeakMap();
const UNITLESS = /^(-(webkit|moz|ms|o)-)?(animation-iteration-count|aspect-ratio|border-image-(outset|slice|width)|box-(flex|flex-group|ordinal-group)|column-count|columns|flex(-grow|-positive|-shrink|-negative|-order)?|grid-(area|(row|column)(-end|-span|-start)?)|font-weight|line-clamp|line-height|opacity|order|orphans|scale|tab-size|widows|z-index|zoom|(fill|flood|stop|stroke)-opacity|stroke-(dasharray|dashoffset|miterlimit|width))$/;

function applyStyle(n, style) {
  if (!style) {
    if (style !== true) n.removeAttribute('style');
    return;
  }
  const next = new Set();
  for (const key in style) {
    const v = style[key];
    if (v == null || typeof v === 'boolean' || v === '') continue;
    const name = key.startsWith('--') ? key : key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()).replace(/^ms-/, '-ms-');
    n.style.setProperty(name, typeof v === 'number' && v && !key.startsWith('--') && !UNITLESS.test(name) ? v + 'px' : String(v));
    next.add(name);
  }
  for (const name of styles.get(n) || []) if (!next.has(name)) n.style.removeProperty(name);
  styles.set(n, next);
}

// Fields.

/** A field keeps what the visitor typed before the page was live. */
export const field = (...args) => ({
  ...h(...args),
  place(c) {
    skip(c);
    const n = c.next;
    const restore = n && n !== c.end && n.localName === this.tag && edit(n);
    element(this, c);
    if (restore) restore();
  },
});

function edit(n) {
  if (n.localName === 'select') {
    const options = [...n.options];
    const selected = options.map((o) => o.selected);
    const initial = options.findLastIndex((o) => o.defaultSelected);
    if (n.multiple
      ? options.some((o, i) => o.defaultSelected !== selected[i])
      : n.selectedIndex !== (initial === -1 ? options.findIndex((o) => !o.disabled) : initial)) {
      return () => options.forEach((o, i) => { o.selected = selected[i]; });
    }
  } else if (n.type !== 'file') {
    const check = n.type === 'checkbox' || n.type === 'radio';
    const key = check ? 'checked' : 'value';
    const before = n[key];
    if (before !== (check ? n.defaultChecked : n.defaultValue)) return () => { if (n[key] !== before) n[key] = before; };
  }
}

function mountFields(s, e) {
  if (!FIELDS) return;
  for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) {
    if (n.nodeType === 1) krateMountFields(n.localName === 'input' ? n.parentNode : n);
  }
}

// Regions.

/** Shows what `build` makes of what `read` gives, again when that changes. */
const region = (read, build) => ({
  read: () => build(read()),
  place(c) {
    // Markers of a region an outer render left.
    while (c.next && c.next !== c.end && c.next[MARK]) {
      const n = c.next;
      c.next = n.nextSibling;
      n.remove();
    }
    const at = { ...c };
    let s;
    let e;
    let prev;
    let inner;
    let first = true;
    createEffect(() => {
      const v = read();
      if (!first && v === prev) return;
      prev = v;
      untrack(() => krateRefsBatch(() => {
        if (inner) inner();
        inner = scoped(() => {
          const tree = build(v);
          if (!e) {
            if (isText(tree)) {
              const text = String(tree);
              if (!s) s = claim(at, text);
              else if (s.data !== text) s.data = text;
              return;
            }
            e = document.createComment('');
            if (s) {
              s.data = '';
              s.after(e);
            } else s = insertAt(at, document.createComment(''));
            s[MARK] = e[MARK] = 1;
          }
          if (first) place(tree, at);
          else {
            const now = { parent: e.parentNode, next: s.nextSibling, end: e };
            place(tree, now);
            removeRest(now, e);
            mountFields(s, e);
          }
        });
      }));
      first = false;
    });
    own(() => inner && inner());
    if (e && !e.parentNode) insertAt(at, e);
    c.next = (e || s).nextSibling;
  },
});

// Props, and elements that take them as they come.

// Keys and values are those of the sources when they are read.
function view(parts, omit = []) {
  const source = (key) => {
    if (omit.includes(key)) return;
    for (let i = parts.length - 1; i >= 0; i--) {
      const part = parts[i]();
      if (part != null && Object.prototype.propertyIsEnumerable.call(part, key)) return part;
    }
  };
  return new Proxy({}, {
    get: (_, key) => source(key)?.[key],
    has: (_, key) => source(key) !== undefined,
    ownKeys: () => [...new Set(parts.flatMap((read) => Object.keys(read() ?? {})))].filter((k) => !omit.includes(k)),
    getOwnPropertyDescriptor: (_, key) => source(key) === undefined
      ? undefined
      : { configurable: true, enumerable: true, get: () => source(key)?.[key] },
  });
}

export const spread = (...parts) => view(parts.map((part) => () => part));
export const liveProps = (get) => view([get]);
export const rest = (src, omit) => view([() => src], omit);

/** <Link> as a value: the anchor that the compiler writes for the others. */
export function Link(props) {
  const attrs = {};
  for (const key of Object.keys(props)) {
    if (key === 'children' || LINK_OPTIONS.includes(key)) continue;
    const read = () => {
      const v = props[key];
      return key === 'href' && typeof v === 'string' && props.basePath !== false ? linkRoute(v) : v;
    };
    attrs[key] = Object.getOwnPropertyDescriptor(props, key).get && !/^(on|ref$)/.test(key) ? read : read();
  }
  return h('a', Object.assign(attrs, linkMarks(props)), props.children);
}

function applySpread(n, props) {
  let last = {};
  let detach;
  own(() => detach && detach());
  createEffect(() => {
    const next = {};
    for (const key of Object.keys(props)) {
      if (/^(children|key|dangerouslySetInnerHTML)$/.test(key)) continue;
      const v = props[key];
      // A function here is what the form submits to.
      if (typeof v === 'function' && /^(a|formA)ction$/.test(key)) {
        n.__cFormAction = () => props[key];
        for (const name of [key.toLowerCase(), key === 'action' ? 'method' : 'formmethod', 'data-krate-action']) n.removeAttribute(name);
        continue;
      }
      next[key] = typeof v === 'function' && key !== 'ref' && !/^on[a-z]/i.test(key) ? v() : v;
    }
    untrack(() => {
      for (const key in { ...last, ...next }) {
        if (key in last && Object.is(last[key], next[key])) continue;
        if (LINKS && key === 'href' && (marked(next) || (n.hasAttribute('data-krate-link') && !('data-krate-no-base' in next)))) setLink(n, next[key]);
        else if (key !== 'ref') setAttr(n, key, next[key]);
        else {
          if (detach) detach();
          detach = next.ref && krateAttachRef(n, next.ref, undefined, 'now');
        }
      }
    });
    last = next;
  });
}

export const spreadEl = (parts, tag, props, ...children) => ({
  place(c) {
    const own = spread(...parts);
    const n = h(tag, props, ...(children.length || !('children' in own) ? children : [dyn(() => own.children)]));
    n.then = (node) => {
      const back = FIELDS && edit(node);
      applySpread(node, own);
      if (back) back();
    };
    place(n, c);
  },
});

export const spreadRef = (...parts) => (n) => {
  if (n) applySpread(n, spread(...parts));
};

const isMade = (v) => {
  if (typeof v === 'function') return true;
  if (!v || typeof v !== 'object' || [Array, Date, Map, Set].some((t) => v instanceof t)) return false;
  const proto = Object.getPrototypeOf(v);
  return !!proto && proto !== Object.prototype;
};

/** What an unknown call gives: what it made is kept, data is read again. */
export function now(read) {
  const get = krateDerived(read);
  const v = untrack(get);
  const parts = v && typeof v === 'object' ? Object.values(Object.getOwnPropertyDescriptors(v)) : [];
  return isMade(v) || parts.some((p) => p.get || isMade(p.value)) ? () => v : get;
}
export const nowProp = (obj, key, read) => once(obj, key, () => now(read))();

/** State a region creates: made on its first run, kept with the component. */
export function keep() {
  const at = scope;
  let value;
  return (make) => (value ||= [untrack(() => within(at, make))])[0];
}

export function capture(fn) {
  const at = scope;
  return function (...args) {
    return within(at, () => fn.apply(this, args));
  };
}

// Context. What is around a place is a list, innermost first.

export function context(value) {
  const ctx = { value, $$typeof: Symbol.for('react.context') };
  ctx.use = ctx.useContext = () => useContext(ctx)();
  ctx.Provider = (props) => provide(ctx, () => props.value, () => props.children);
  return ctx;
}

export const provide = (ctx, get, build) => ({
  place(c) {
    const at = bag();
    at.given = { ctx, get, up: at.given };
    own(() => {
      at.dead = true;
      end(at);
    });
    within(at, () => place(build(), c));
  },
});

export function useContext(ctx) {
  let at = scope && scope.given;
  while (at && at.ctx !== ctx) at = at.up;
  return at ? at.get : () => ctx && ctx.value;
}

export function consumer(ctx, render) {
  const get = useContext(ctx);
  return dyn(() => (typeof render === 'function' ? render(get()) : null));
}

// `<X.Provider>` and `X.use()` where X is not known to be a context.
const isContext = (x) => !!x && /context/.test(String(x.$$typeof));

export const provider = (x, props) => isContext(x)
  ? provide(x, () => props.value, () => props.children)
  : el(x.Provider, props);

export const consumerPart = (x, props) => isContext(x) ? consumer(x, props.children) : el(x.Consumer, props);

export function contextUse(x, method) {
  if (isContext(x)) return useContext(x);
  const v = x[method]();
  return () => v;
}

// Code that looks into markup.

export const isValidElement = (v) => !!v && typeof v === 'object' && !!(v.tag || v.type);

export function cloneElement(v, props, ...children) {
  if (!isValidElement(v)) return v;
  if (v.type) return el(v.type, spread(v.props, props, children.length ? { children: children.length > 1 ? children : children[0] } : null));
  const own = props && Object.prototype.hasOwnProperty.call(props, 'children');
  return { ...v, props: spread(v.props, props), children: children.length ? children : own ? [props.children] : v.children };
}

const flat = (v) => [v].flat(Infinity);
const empty = (v) => v == null || typeof v === 'boolean';
const listed = (v) => (v == null ? [] : flat(v).map((c) => (empty(c) ? null : c)));
const shown = (v) => flat(v).filter((c) => !empty(c));

export const Children = {
  map: (v, fn, self) => (v == null ? v : listed(v).flatMap((c, i) => shown(fn.call(self, c, i)))),
  forEach: (v, fn, self) => listed(v).forEach((c, i) => fn.call(self, c, i)),
  count: (v) => listed(v).length,
  toArray: shown,
  only(v) {
    if (!isValidElement(v)) throw new Error('React.Children.only expected to receive a single React element child.');
    return v;
  },
};

/** asChild: the one child with these props merged in, as Radix does. */
export function Slot(props) {
  let child = props.children;
  let all;
  let index;
  for (let i = 0; i < 8 && child; i++) {
    if (child.read) child = child.read();
    else if (Array.isArray(child)) {
      const nodes = shown(child);
      const at = nodes.findIndex((c) => c.type?.__krateSlottable);
      if (at < 0) child = nodes.find((c) => isValidElement(c) || c.read);
      else {
        all = nodes;
        index = at;
        child = nodes[at].props.children;
      }
    } else if (child.type?.__krateSlottable) child = child.props.children;
    else break;
  }
  if (!isValidElement(child)) return null;
  const theirs = child.props || {};
  const merged = {};
  for (const key of Object.keys(props)) {
    const v = props[key];
    const own = theirs[key];
    if (key === 'children') continue;
    if (key === 'class' || key === 'className') {
      const name = 'class' in theirs || !('className' in theirs) ? 'class' : 'className';
      const last = theirs[name];
      merged[name] = () => [init(v), init(last)].filter(Boolean).join(' ');
    } else if (key === 'ref') merged.ref = own && v && own !== v ? refs(own, v) : own || v;
    else if (/^on[A-Z]/.test(key) && typeof v === 'function' && typeof own === 'function') {
      merged[key] = (...args) => {
        own(...args);
        if (!args[0]?.defaultPrevented) v(...args);
      };
    } else if (key === 'style' && own && v && typeof init(v) === 'object') merged.style = () => ({ ...init(v), ...init(own) });
    else if (!(key in theirs)) merged[key] = v;
  }
  if (!all) return cloneElement(child, merged);
  all.splice(index, 1, ...shown(child.type ? theirs.children : child.children));
  return cloneElement(child, merged, ...all);
}

/** createPortal: what the server wrote for it is in a template here. */
export const portal = (build, target) => ({
  place(c) {
    skip(c);
    const t = c.next;
    const anchor = document.createComment('');
    const sent = t && t !== c.end && t.localName === 'template' && t.hasAttribute('data-krate-portal');
    if (sent) {
      c.next = t.nextSibling;
      t.replaceWith(anchor);
    } else insertAt(c, anchor);
    const into = target();
    if (!into || !into.nodeType) return;
    const s = document.createComment('');
    const e = document.createComment('');
    into.append(s);
    if (sent) into.append(t.content);
    into.append(e);
    const page = document.getElementById('root');
    if (into.nodeType === 1 && !(page && page.contains(into))) krateEventRoot(into);
    const at = { parent: into, next: s.nextSibling, end: e };
    place(build(), at);
    removeRest(at, e);
    // Events go on from where the portal is.
    for (let n = s.nextSibling; n !== e; n = n.nextSibling) n.__kpp = n.__cpp = anchor;
    own(() => {
      while (s.nextSibling && s.nextSibling !== e) s.nextSibling.remove();
      s.remove();
      e.remove();
    });
  },
});

// Elements that the build makes.

const bound = (props) => Object.keys(props).some((key) => key === 'ref' || /^on[A-Z]/.test(key) ||
  Object.getOwnPropertyDescriptor(props, key).get);

// The server's stays as it is when nothing about it can change.
const built = (props, tag, make, bind) => ({
  place(c) {
    skip(c);
    const n = c.next;
    if (!n || n === c.end || n.localName !== tag) return place(make(), c);
    c.next = n.nextSibling;
    if (!bound(props)) return;
    if (bind) return bind(n);
    n.remove();
    place(make(), c);
  },
});

export function image(props) {
  const attrs = {};
  for (const name of Object.keys(props)) {
    if (/^(priority|quality|placeholder|blurDataURL|loader|unoptimized|fill|layout|objectFit|objectPosition|lazyBoundary|lazyRoot|onLoadingComplete|children)$/.test(name)) continue;
    if (name === 'src') attrs.src = () => props.src?.src ?? props.src;
    else if (name === 'ref' || /^on[a-z]/i.test(name)) attrs[name] = props[name];
    else attrs[name] = () => props[name];
  }
  if (!('fetchpriority' in props || 'fetchPriority' in props)) attrs.fetchpriority = () => (props.priority ? 'high' : null);
  if (!('loading' in props)) attrs.loading = () => (props.priority ? null : 'lazy');
  if (!('decoding' in props)) attrs.decoding = () => (props.priority ? null : 'async');
  return built(props, 'picture', () => h('img', attrs));
}

export function syntaxHighlight(props) {
  const text = () => String(props.children ?? '').trim();
  const pre = {
    class: () => (props.lang ? 'chroma' : null),
    'data-highlight-lines': () => props.highlight || null,
  };
  const code = { class: () => (props.lang ? 'language-' + props.lang : null) };
  return built(props, 'pre', () => h('pre', pre, h('code', code, text)), (n) => {
    const inner = n.querySelector('code');
    if (!inner) return;
    for (const key in pre) createEffect(() => setAttr(n, key, pre[key]()));
    createEffect(() => setAttr(inner, 'class', code.class()));
    let last;
    createEffect(() => {
      const now = text();
      // Keep highlighted tokens until the source changes.
      if (last !== now && (last !== undefined || !inner.childElementCount)) inner.textContent = now;
      last = now;
    });
  });
}

function iconOf(props, find) {
  const make = (asset) => {
    if (!asset) return h('span', {});
    const attrs = { ...asset[0] };
    for (const key of Object.keys(props)) {
      if (key === 'name' || key === 'children') continue;
      const get = key === 'ref' || /^on[a-z]/i.test(key) ? props[key] : () => props[key];
      if (key === 'size') attrs.width = attrs.height = get;
      else attrs[key] = get;
    }
    attrs.dangerouslySetInnerHTML = { __html: asset[1] };
    return h('svg', attrs);
  };
  return {
    place(c) {
      skip(c);
      const n = c.next;
      const sent = n && n !== c.end && (n.localName === 'svg' || n.localName === 'span');
      if (sent && !bound(props)) {
        c.next = n.nextSibling;
        if (n.localName === 'svg' || !find(props.name)) return;
      }
      // An empty span stands for an icon the build did not know.
      if (sent && n.localName === 'span' && untrack(() => find(props.name))) {
        c.next = n.nextSibling;
        n.remove();
      }
      place(bound(props) ? region(() => find(props.name), make) : make(find(props.name)), c);
    },
  };
}

// The build puts an icon in place of its name, or fills the table.
const written = (name) => (name && typeof name === 'object' ? name : undefined);
const iconAssets = new Map();

export const icon = (props) => iconOf(props, written);
export const iconNamed = (props) => iconOf(props, (name) => written(name) || iconAssets.get(name));

export const dyn = (fn) => region(fn, (v) => v);
export const root = (v) => v;

/** The value of children that a component tests. */
export function kids(v) {
  while (v && v.read) v = v.read();
  return v;
}

export const cond = (test, a, b) => region(() => !!test(), (s) => (s ? a() : b ? b() : null));
export const and = (test, a) => region(() => {
  const v = test();
  return v ? AND : v;
}, (s) => (s === AND ? a() : s));
export const or = (test, b) => region(() => test() || AND, (s) => (s === AND ? b() : s));
export const nullish = (test, b) => region(() => test() ?? AND, (s) => (s === AND ? b() : s));
export const keyed = (key, build) => region(key, build);
const AND = {};

/** Elements of the page that are as the server rendered them. */
export const still = (count) => ({
  place(c) {
    while (count--) {
      skip(c);
      if (c.next) c.next = c.next.nextSibling;
    }
  },
});

// Lists.

const keyOf = (key, item, i) => {
  const k = key && key(item, i);
  return k == null ? String(i) : typeof k === 'object' ? k : '$' + k;
};

/** A `.map()`; with `mode` 1 its rows get the item and index as getters. */
export const list = (items, key, build, mode) => ({
  place(c) {
    let s = c.next;
    let e;
    let rows = [];
    while (s && s !== c.end && s.nodeType === 8 && s.data.startsWith('/k:')) s = s.nextSibling;
    const found = s && s !== c.end && s.nodeType === 8 && s.data.startsWith('k:');
    if (found) {
      e = s.nextSibling;
      while (e && e !== c.end && e.data !== '/' + s.data) e = e.nextSibling;
      c.next = e.nextSibling;
    } else {
      insertAt(c, (s = document.createComment('')));
      insertAt(c, (e = document.createComment('')));
    }
    let first = found;
    createEffect(() => {
      const all = items();
      const next = all == null ? [] : Array.isArray(all) ? all : all[Symbol.iterator] ? [...all] : [];
      untrack(() => krateRefsBatch(() => {
        if (first) rows = serverRows(s, e, next, key);
        first = false;
        rows = update(rows, next, e, key, build, mode);
      }));
    });
    own(() => rows.forEach((r) => r.end && r.end()));
  },
});

// The rows between the markers: each one element, or between its own markers.
function serverRows(s, e, items, key) {
  const rows = [];
  let n = s.nextSibling;
  if (s.data.endsWith(';1')) {
    const nodes = [];
    for (; n !== e; n = n.nextSibling) nodes.push(n);
    if (nodes.length === items.length && nodes.every((x) => x.nodeType === 1)) {
      return nodes.map((x, i) => ({ key: keyOf(key, items[i], i), from: x, to: x }));
    }
    n = s.nextSibling;
  }
  while (n !== e) {
    let to = n;
    if (n.nodeType === 8 && n.data.startsWith(s.data + ':')) {
      while (to !== e && to.data !== '/' + n.data) to = to.nextSibling;
    }
    const next = to === e ? n.nextSibling : to.nextSibling;
    if (to !== n && to !== e) {
      let k = n.data.slice(s.data.length + 1);
      try {
        k = decodeURIComponent(k);
      } catch {
        // As it is.
      }
      rows.push({ key: k, from: n, to });
    } else n.remove();
    n = next;
  }
  return rows;
}

function removeRow({ end, from, to }) {
  if (end) end();
  while (from !== to) {
    const next = from.nextSibling;
    from.remove();
    from = next;
  }
  to.remove();
}

function update(old, items, end, key, build, mode) {
  const parent = end.parentNode;
  const keys = items.map((item, i) => keyOf(key, item, i));
  const same = (r, i) => r.end && (mode || (r.item === items[i] && (build.length < 2 || r.index === i)));
  if (keys.length === old.length && old.every((r, i) => r.key === keys[i] && same(r, i))) {
    old.forEach((r, i) => setItem(r, items[i]));
    return old;
  }
  const at = new Map();
  const twice = new Map();
  keys.forEach((k, i) => {
    if (at.has(k)) {
      const n = (twice.get(k) || 0) + 1;
      twice.set(k, n);
      keys[i] = k = '!' + n + ':' + String(k);
    }
    at.set(k, i);
  });
  if (old.length && !old[0].end) {
    // The same for the rows of the server; those with keys no item has are
    // taken in order.
    const seen = new Map();
    for (const r of old) {
      const n = seen.get(r.key) || 0;
      seen.set(r.key, n + 1);
      if (n) r.key = '!' + n + ':' + String(r.key);
    }
    const had = new Set(old.map((r) => r.key));
    old.forEach((r, i) => {
      if (i < keys.length && !at.has(r.key) && !had.has(keys[i])) r.key = keys[i];
    });
  }
  const restore = focus(parent);
  const rows = new Array(items.length);
  const from = new Array(items.length).fill(-1);
  const gone = [];
  old.forEach((r, was) => {
    const i = at.get(r.key);
    if (i !== undefined && (!r.end || same(r, i))) {
      rows[i] = r;
      from[i] = was;
    } else gone.push(r);
  });
  krateMuteEvents(() => gone.forEach(removeRow));
  rows.forEach((r, i) => {
    if (!r.end) return bind(r, { parent, next: r.from }, items[i], i, build, mode);
    setItem(r, items[i]);
    if (r.index !== i) {
      r.index = i;
      if (r.setIndex) r.setIndex(i);
    }
  });
  // New rows go in together, each run of them before the row after it.
  const made = [];
  for (let i = 0, f; i < items.length; i++) {
    if (rows[i]) f = null;
    else {
      if (!f) {
        made[i] = f = document.createDocumentFragment();
        f.into = parent;
      }
      bind((rows[i] = { key: keys[i] }), { parent: f, next: null }, items[i], i, build, mode);
    }
  }
  const stay = longest(from);
  krateMuteEvents(() => {
    let before = end;
    for (let i = items.length - 1; i >= 0; i--) {
      const r = rows[i];
      if (made[i]) parent.insertBefore(made[i], before);
      else if (from[i] >= 0 && !stay.has(i) && r.to.nextSibling !== before) {
        for (let n = r.from, next; n; n = next) {
          next = n === r.to ? null : n.nextSibling;
          parent.insertBefore(n, before);
        }
      }
      if (from[i] >= 0 || made[i]) before = r.from;
    }
    if (restore) restore();
  });
  return rows;
}

function setItem(r, item) {
  if (r.item !== item) {
    r.item = item;
    if (r.setItem) r.setItem(() => item);
  }
}

// Renders a row at the cursor: over the nodes the server made for it, or new.
function bind(r, c, item, i, build, mode) {
  const { parent } = c;
  const prev = r.from ? r.from.previousSibling : parent.lastChild;
  const after = r.to ? r.to.nextSibling : null;
  const marked = r.to !== r.from;
  if (marked) c.next = r.from.nextSibling;
  c.end = marked ? r.to : after;
  r.item = item;
  r.index = i;
  r.end = scoped(() => {
    let index = i;
    if (mode) {
      let get;
      [get, r.setItem] = createSignal(item);
      item = get;
      index = () => r.index;
      if (build.length !== 1) [index, r.setIndex] = createSignal(i);
    }
    place(build(item, index), c);
    if (r.from) removeRest(c, c.end);
  });
  if (marked) return;
  const first = prev ? prev.nextSibling : parent.firstChild;
  if (first && first !== after && first.nodeType === 1 && first.nextSibling === after) r.from = r.to = first;
  else {
    r.from = parent.insertBefore(document.createComment(''), first);
    r.to = parent.insertBefore(document.createComment(''), after);
  }
}

// The rows that can stay: a longest run of old places in order.
function longest(from) {
  const tails = [];
  const prev = [];
  from.forEach((v, i) => {
    if (v < 0) return;
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (from[tails[mid]] < v) lo = mid + 1;
      else hi = mid;
    }
    prev[i] = tails[lo - 1];
    tails[lo] = i;
  });
  const out = new Set();
  for (let i = tails.at(-1); i !== undefined; i = prev[i]) out.add(i);
  return out;
}

// A browser blurs an element it moves.
function focus(parent) {
  const n = document.activeElement;
  if (!n || n === document.body || !parent.contains(n)) return;
  let range;
  try {
    range = typeof n.selectionStart === 'number' && [n.selectionStart, n.selectionEnd, n.selectionDirection || undefined];
  } catch {
    // Not every field has a selection.
  }
  return () => {
    if (document.activeElement === n || !n.isConnected) return;
    n.focus({ preventScroll: true });
    try {
      if (range) n.setSelectionRange(...range);
    } catch {
      // Nor sets one.
    }
  };
}

// Small helpers of compiled code (see prelude.js).

export const dispatch = (get) => function (event) {
  const fn = get();
  if (typeof fn === 'function') return fn.call(this, event);
};

export const dflt = (v, d) => (v === undefined ? d() : v);
export const init = (v) => (typeof v === 'function' ? v() : v);
export const useRef = (current) => ({ current });
export const createRef = () => ({ current: null });
export const ref = (r) => r;
export const refs = (...all) => (n) => {
  const undo = all.map((r) => r && krateSetRef(r, n));
  return () => undo.forEach((u) => u && u());
};

export const bindRef = (get) => (n) => {
  if (!n) return;
  let undo;
  createEffect(() => {
    const r = get();
    untrack(() => {
      if (undo) undo();
      undo = r && krateSetRef(r, n);
    });
  });
  return () => undo && undo();
};

export const attr = (name, get) => (n) => {
  if (n) {
    createEffect(() => {
      const v = get();
      if (v == null || v === false) n.removeAttribute(name);
      else n.setAttribute(name, v === true ? '' : String(v));
    });
  }
};
export const selectValue = () => null;

export const autoFocus = (get) => (n) => {
  if (n && n.focus && untrack(get)) queueMicrotask(() => n.isConnected && n.focus());
};

export const innerHTML = (get) => (n) => {
  if (!n) return;
  let first = n.firstChild;
  createEffect(() => {
    const v = get();
    const html = v && v.__html != null ? String(v.__html) : '';
    if (!first && n.innerHTML !== html) n.innerHTML = html;
    first = null;
  });
};

const made = /* @__PURE__ */ new WeakMap();

export function once(obj, key, fn) {
  let m = made.get(obj);
  if (!m) made.set(obj, (m = new Map()));
  if (!m.has(key)) m.set(key, fn());
  return m.get(key);
}

// Names are for error messages, and nothing here has any.
export const named = () => {};

export function plain(fn) {
  fn.__kplain = (props) => dyn(() => fn(props));
}

// The page.

const LIVE = Symbol('live');

export function flushSync(fn) {
  const v = fn && fn();
  krateFlushSync();
  return v;
}

/** useImperativeHandle */
export function imperativeHandle(r, create, deps) {
  createEffectDeps(() => (r ? krateSetRef(r, create()) : undefined), deps, 'layout');
}

export const lazyHTML = (load) => (n) => {
  if (!n || n.firstChild) return;
  load().then((m) => {
    if (!n.firstChild) n.innerHTML = m.default;
  });
};

export function hydrateRoot(Component, props, id) {
  const n = document.getElementById(id);
  if (!n) return;
  krateRefsBatch(() => {
    n[LIVE] = scoped(() => {
      const c = { parent: n, next: n.firstChild };
      place(el(Component, props), c);
      removeRest(c, null);
    });
  });
  if (FIELDS) krateMountFields(n);
}

export function disposeNode(n) {
  if (n[LIVE]) n[LIVE]();
  n[LIVE] = null;
}
