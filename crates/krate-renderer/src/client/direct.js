// What code that direct.rs writes calls: "krate:direct". Every export stands
// alone, so that a page bundles only what its markup needs.
//
// Markup is a function of a cursor { p, n, f }: the parent, the node that
// comes next, and whether the nodes are a new copy of the markup's HTML (f)
// or the ones the server sent. It finds its nodes by walking them in order
// and binds what changes. `part(html, fn)` is markup that can also be made.
//
// The order of updates is that of compact.js, which the browser differential
// compares too.

import { linkMarks, linkRoute } from 'krate:dist/link.js';
import { withBase } from 'krate:dist/base-path.js';

// The build turns this off when no code has an effect.
const EFFECTS = true;
// And this one for small pages: after a change everything that shows state
// looks at it, so nothing has to keep who reads what. What was made in a
// region is looked at, and forgotten, with the region.
const TRACK = true;
// Off when no element with a handler is in another one.
const NESTED = true;

// On when a part of a page has the runtime: see "Units".
const MIXED = true;
// On when a handler asks an event for what only React's have.
const DRESS = true;
// On when build plugins put markup in the documents.
const PLUGINS = true;

// State.

let watcher = null;
let owner = null;
let rendering = 0;
let queue = [];
const changed = new Set();
// For effects (see compact.js): the commit whose state is read, the last one,
// and the state with values of earlier ones.
let seen = null;
let epoch = 0;
const needed = new Set();
const pasts = new Set();

// Without TRACK: what shows state, in order, and how often that changed.
let shows = [];
let version = 0;

const own = (fn) => TRACK && owner && owner.push(fn);

function within(w, o, fn) {
  if (!TRACK) return fn();
  const prev = [watcher, owner];
  watcher = w;
  owner = o;
  try {
    return fn();
  } finally {
    [watcher, owner] = prev;
  }
}

export const untrack = (fn) => within(null, owner, fn);

function track(subs) {
  if (TRACK && watcher) {
    subs.add(watcher);
    watcher.from.add(subs);
  }
}

function unlink(e) {
  for (const subs of e.from) subs.delete(e);
  e.from.clear();
}

function notify(subs) {
  if (!TRACK) {
    version++;
    return;
  }
  for (const e of [...subs]) {
    if (e.mark) e.mark();
    else if (!e.queued && e !== giving) {
      e.queued = true;
      queue.push(e);
    }
  }
}

// 0: nothing waits for a flush, 1: a microtask does, 2: a task.
let mode = 0;
let token = 0;

function schedule(soon) {
  if (mode === 1 || (mode && !soon)) return;
  const mine = ++token;
  const go = () => mine === token && flush();
  mode = soon ? 1 : 2;
  if (soon) queueMicrotask(go);
  else setTimeout(go);
}

export function signal(value) {
  const subs = new Set();
  return [
    () => (track(subs), value),
    (next) => {
      if (typeof next === 'function') next = next(value);
      if (Object.is(next, value)) return;
      value = next;
      notify(subs);
      schedule(true);
    },
  ];
}

/** useState: outside of a render, its value is the one on the page. */
export function state(value) {
  const subs = new Set();
  let shown = value;
  let past;
  const prune = (min) => {
    while (past.length > 1 && past[1][0] <= min) past.shift();
    if (past.length < 2) {
      past = null;
      pasts.delete(prune);
    }
  };
  const commit = () => {
    if (EFFECTS && (past || needed.size) && !Object.is(shown, value)) {
      (past ||= [[0, shown]]).push([epoch, value]);
      pasts.add(prune);
    }
    shown = value;
  };
  return [
    () => {
      track(subs);
      if (EFFECTS && seen !== null && past) return (past.findLast((p) => p[0] <= seen) || past[0])[1];
      return rendering ? value : shown;
    },
    (next) => {
      if (typeof next === 'function') next = next(value);
      if (Object.is(next, value)) return;
      value = next;
      changed.add(commit);
      notify(subs);
      schedule(rendering || events || (EFFECTS && committing) || (MIXED && window.event));
    },
  ];
}

// The state of CSS signals. A style sheet does what these say.

const marks = (o) => {
  for (const kind of ['trigger', 'panel', 'close']) o[kind] = (value) => ({ 'data-krate-scope': kind, value });
  return o;
};

export function cssState(value) {
  const o = marks(signal(value));
  const [get] = o;
  o.current = get;
  o.is = (v) => get() === v;
  o.on = () => !!get();
  o.off = () => !get();
  return o;
}

export function cssFlags(names) {
  const all = {};
  for (const name of names) all[name] = signal(false)[0];
  const o = marks([all, () => {}]);
  o.is = (name) => all[name]?.() ?? false;
  return o;
}

export function reducer(reduce, value, init) {
  const [get, set] = state(typeof init === 'function' ? init(value) : value);
  return [get, (action) => set((prev) => reduce(prev, action))];
}

export function derived(fn, triggers) {
  let value;
  if (!TRACK) {
    let at;
    return () => {
      if (!rendering && changed.size) return fn();
      if (at !== version) {
        value = fn();
        at = version;
      }
      return value;
    };
  }
  const subs = new Set();
  const e = {
    from: new Set(),
    stale: true,
    mark() {
      if (e.stale) return;
      e.stale = true;
      notify(subs);
    },
  };
  own(() => {
    e.dead = true;
    unlink(e);
  });
  return () => {
    track(subs);
    if (e.dead || (!rendering && changed.size) || (EFFECTS && seen !== null && pasts.size)) return untrack(fn);
    if (e.stale) {
      unlink(e);
      value = within(e, null, () => {
        if (triggers) triggers();
        return fn();
      });
      e.stale = false;
    }
    return value;
  };
}

export function memo(fn, deps) {
  let prev;
  let value;
  return () => {
    const next = [...(deps() || [])];
    if (!prev || next.length !== prev.length || next.some((v, i) => !Object.is(v, prev[i]))) {
      value = untrack(fn);
      prev = next;
    }
    return value;
  };
}

/** useCallback: a render makes it, not its first call. */
export function callback(fn, deps) {
  const read = memo(fn, deps);
  effect(read);
  return read;
}

export const propsOf = (v) => {
  const proto = v && typeof v === 'object' ? Object.getPrototypeOf(v) : 0;
  return proto === null || proto === Object.prototype
    ? Object.keys(v).filter((k) => k !== 'children').map((k) => v[k])
    : [v];
};

export const hook = (v) => (typeof v === 'function' ? v : () => v);
export const init = (v) => (typeof v === 'function' ? v() : v);
export const dflt = (v, d) => (v === undefined ? d() : v);
export const box = (current) => ({ current });

const made = /* @__PURE__ */ new WeakMap();

export function once(obj, key, fn) {
  let m = made.get(obj);
  if (!m) made.set(obj, (m = {}));
  return key in m ? m[key] : (m[key] = fn());
}

let ids = 0;

function run(e) {
  const prev = [comp, seen, around, provided];
  comp = e.comp;
  around = e.around;
  provided = e.provided;
  seen = null;
  unlink(e);
  rendering++;
  try {
    within(e, null, e.fn);
  } finally {
    rendering--;
    [comp, seen, around, provided] = prev;
  }
}

// What a context gives where code runs: { context, get, up }.
let provided = null;

export const context = (value) => ({ value });

export function useContext(of) {
  for (let p = provided; p; p = p.up) if (p.of === of) return p.get;
  return () => of.value;
}

/** Places markup in which `of` gives what `get` gives. */
export function provide(c, of, get, fn) {
  const prev = provided;
  provided = { of, get, up: prev };
  try {
    fn(c);
  } finally {
    provided = prev;
  }
}

/** useSyncExternalStore. */
export function store(subscribe, get, server) {
  let value = server ? server() : get();
  const [read, set] = state(value);
  const check = () => {
    const next = get();
    if (Object.is(next, value)) return;
    value = next;
    set(() => next);
  };
  attach(() => {
    const end = subscribe(check);
    own(() => end && end());
    check();
  });
  return read;
}

let serverIds;
let clientIds = 0;
const nextId = () => (clientIds++).toString(32);

export function krateHydrateIds(ids, hydrate) {
  serverIds = new Map();
  for (const entry of ids.reverse()) {
    const [site, id] = entry.split(':');
    serverIds.set(site, [...(serverIds.get(site) || []), id]);
  }
  hydrate();
}

export const useId = (site) => {
  const ids = serverIds && serverIds.get(site);
  return ids && ids.length ? ids.pop() : '_r_' + nextId() + '_';
};

// What waits until all of an update is in the document: refs.
let attaching = [];

function attach(fn) {
  const at = owner;
  attaching.push(() => {
    if (!at || !at.dead) within(null, at, fn);
  });
}

function attachAll() {
  const all = attaching;
  attaching = [];
  all.forEach(attempt);
}

// A ref that sets state does not run again for that.
let giving;

function effect(fn) {
  if (!TRACK) {
    fn();
    shows.push(fn);
    return;
  }
  const e = { id: ids++, fn, from: new Set(), comp, around, provided };
  own(() => {
    e.dead = true;
    unlink(e);
  });
  run(e);
  return e;
}

// What holds an effect was made before it, and runs before it.
function flush() {
  if (EFFECTS) flushPassive();
  mode = 0;
  token++;
  if (!TRACK) show(shows);
  // One that is queued on the way takes its place among those that wait.
  const now = {};
  let all = [];
  let i = 0;
  while (TRACK && (queue.length || i < all.length)) {
    if (queue.length) {
      all = [...all.slice(i), ...queue].sort((a, b) => a.id - b.id);
      queue = [];
      i = 0;
    }
    const e = all[i++];
    e.queued = false;
    e.times = e.flush === now ? e.times + 1 : 0;
    e.flush = now;
    if (e.times > 99) e.dead = true;
    if (!e.dead) attempt(() => run(e), e);
  }
  mode = 0;
  token++;
  commit();
}

function show(all) {
  rendering++;
  all.forEach(attempt);
  rendering--;
}

function commit() {
  if (EFFECTS && changed.size) epoch++;
  for (const fn of changed) fn();
  changed.clear();
  attachAll();
  if (EFFECTS) commitEffects();
  else if (MIXED && flushUnits) flushUnits();
}

// `at`: what runs, for an error boundary of a unit that is around it.
function attempt(fn, at) {
  try {
    fn();
  } catch (error) {
    if (MIXED && at && at.around && handleUnit) handleUnit(error, at.around);
    else reportError(error);
  }
}

// Effects, as in compact.js: after a commit when what they depend on has
// changed, children before parents; passive ones after the next paint.

let comp = { kids: [], hooks: [] };
const top = comp;
const dirty = new Set();
let first = false;
let timer = false;
let port;
let cleanups = [];
let setups = [];
let nested = 0;
let updated = false;
let committing = 0;
let sync = false;

/** A component with effects: what it renders is in it, until `leave`. */
export function enter() {
  const up = comp;
  const at = (comp = { up, kids: [], hooks: [] });
  up.kids.push(at);
  own(() => up.kids.splice(up.kids.indexOf(at), 1));
}

export const leave = (fn) => (c) => {
  fn(c);
  comp = comp.up;
};

/** createEffect: runs now, and when what it read changes. */
export function watch(fn) {
  let end;
  const stop = () => {
    const last = end;
    end = null;
    if (last) last();
  };
  effect(() => {
    untrack(stop);
    const at = watcher;
    end = scoped(() => {
      const undo = within(at, owner, fn);
      if (typeof undo === 'function') own(undo);
    });
  });
  own(stop);
  return stop;
}

export const same = (fn) => fn;
export const onCleanup = own;

export function onMount(fn) {
  let dead;
  own(() => { dead = true; });
  queueMicrotask(() => dead || untrack(fn));
}

export function effects(fn, deps, phase) {
  const x = { fn, phase, around };
  let prev;
  comp.hooks.push(x);
  own(() => {
    x.dead = true;
    dirty.delete(x);
    undo(x);
  });
  effect(() => {
    const value = deps && deps();
    const next = deps && value == null ? null : [...(value || [])];
    if (prev && next && prev.length === next.length && next.every((v, i) => Object.is(v, prev[i]))) return;
    prev = next;
    dirty.add(x);
    if (first) return;
    first = true;
    queueMicrotask(() => {
      if (mode || queue.length) return;
      flushPassive();
      commit();
    });
  });
}

function readAt(at, fn) {
  const prev = seen;
  seen = at;
  try {
    return untrack(fn);
  } finally {
    seen = prev;
  }
}

function undo(x) {
  const fn = x.undo;
  x.undo = null;
  if (!fn) return;
  if (x.phase === 'passive') {
    cleanups.push(() => attempt(fn, x));
    passive();
  } else fn();
}

// A setup and its cleanup see the state of the commit they belong to.
function setup(x, at = { epoch }) {
  if (x.dead) return;
  const idle = !mode;
  const fn = readAt(at.epoch, x.fn);
  if (typeof fn === 'function') {
    needed.add(at);
    x.undo = () => {
      try {
        readAt(at.epoch, fn);
      } finally {
        needed.delete(at);
      }
    };
  }
  if (x.phase !== 'passive' && idle && mode) updated = true;
}

function commitEffects() {
  first = false;
  const now = sync;
  sync = false;
  nested = updated ? nested + 1 : 0;
  updated = false;
  const order = [];
  if (dirty.size) {
    const visit = (at) => {
      at.kids.forEach(visit);
      order.push(at.hooks.filter((x) => dirty.has(x)));
    };
    if (nested > 50) {
      nested = 0;
      reportError(new Error('Maximum update depth exceeded'));
    } else visit(top);
    dirty.clear();
  }
  committing++;
  for (const hooks of order) {
    for (const x of hooks) {
      if (x.phase === 'insertion') attempt(() => {
        undo(x);
        setup(x);
      }, x);
    }
    for (const x of hooks) if (x.phase === 'layout') attempt(() => undo(x), x);
  }
  const all = order.flat();
  for (const x of all) if (x.phase === 'layout') attempt(() => setup(x), x);
  for (const x of all) {
    if (x.phase === 'passive') {
      undo(x);
      const at = { epoch };
      setups.push(() => attempt(() => setup(x, at), x));
      passive();
    }
  }
  if (MIXED && flushUnits) flushUnits();
  if (now) flushPassive();
  committing--;
  if (pasts.size) {
    const min = Math.min(epoch, ...[...needed].map((at) => at.epoch));
    for (const prune of pasts) prune(min);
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
  committing++;
  while (cleanups.length || setups.length) {
    const all = [...cleanups, ...setups];
    cleanups = [];
    setups = [];
    all.forEach(attempt);
  }
  committing--;
  timer = false;
}

/** Runs `fn`; what it makes ends with the function this returns. */
function scoped(fn) {
  const all = [];
  if (!TRACK) {
    const prev = shows;
    shows = all;
    try {
      fn();
    } finally {
      shows = prev;
    }
    return all;
  }
  within(null, all, fn);
  return () => {
    all.dead = true;
    all.forEach((end) => end());
  };
}

// The cursor.

/** The next element. */
export function next(c) {
  let n = c.n;
  while (n.nodeType !== 1) {
    if (PLUGINS && n.data === 'krate:plugin') while (n.data !== '/krate:plugin') n = n.nextSibling;
    n = n.nextSibling;
  }
  c.n = n.nextSibling;
  return n;
}

export function skip(c, count) {
  while (count--) next(c);
}

/** The input of a CSS scope, which not every option has where it is used. */
export function hidden(c) {
  let n = c.n;
  while (n && n.nodeType !== 1) n = n.nextSibling;
  if (n && n.localName === 'input' && n.classList.contains('krc-h')) c.n = n.nextSibling;
}

export const into = (c, n) => ({ p: n, n: n.firstChild, f: c.f });

const put = (c, n) => c.p.insertBefore(n, c.n);
const mark = (c) => put(c, document.createComment(''));

const str = (v) => (typeof v === 'function' ? str(v()) : v == null || typeof v === 'boolean' ? '' : Array.isArray(v) ? v.map(str).join('') : String(v));

/**
 * Goes past a text, which may be joined with the next ones. A server that had
 * other values sent another text: these take its place.
 */
export function literal(c, s) {
  const n = c.n;
  if (n && n.nodeType === 3) {
    c.n = n.nextSibling;
    if (n.data === s) return n;
    if (n.data.startsWith(s)) {
      c.n = n.splitText(s.length);
      return n;
    }
    n.remove();
  }
  return put(c, document.createTextNode(s));
}

export function text(c, get) {
  let n;
  effect(() => {
    const s = str(get());
    if (!n) n = c.f || !s ? put(c, document.createTextNode(s)) : literal(c, s);
    else if (n.data !== s) n.data = s;
  });
}

/** The text of an element that has nothing else. */
export function only(n, get) {
  effect(() => {
    const s = str(get());
    const t = n.firstChild;
    if (!t || t.nextSibling || t.nodeType !== 3) n.textContent = s;
    else if (t.data !== s) t.data = s;
  });
}

/** The same for what cannot change. */
export const fill = (n, v) => { n.textContent = str(v); };

// Attributes.

const set = (n, name, v) => {
  if (v == null || v === false || typeof v === 'function' || typeof v === 'symbol') n.removeAttribute(name);
  else {
    v = v === true ? '' : String(v);
    if (n.getAttribute(name) !== v) n.setAttribute(name, v);
  }
};

export const attr = (n, name, get) => effect(() => set(n, name, init(get())));

/** aria- and data- attributes have "true" and "false". */
export const words = (n, name, get) => effect(() => {
  const v = init(get());
  set(n, name, typeof v === 'boolean' ? String(v) : v);
});

// eslint-disable-next-line no-control-regex
const SCRIPT = /^[\u0000-\u001F ]*j[\r\n\t]*a[\r\n\t]*v[\r\n\t]*a[\r\n\t]*s[\r\n\t]*c[\r\n\t]*r[\r\n\t]*i[\r\n\t]*p[\r\n\t]*t[\r\n\t]*:/i;

const reurl = (n, name, v) => set(n, name, SCRIPT.test(v) ? "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')" : v);

export const url = (n, name, get) => effect(() => reurl(n, name, init(get())));

const reclass = (n, v) => {
  const s = v == null || v === false ? '' : String(v);
  const had = n.getAttribute('class');
  if (had !== s && (s || typeof v === 'string' || had !== null)) n.setAttribute('class', s);
};

export const cls = (n, get) => effect(() => reclass(n, init(get())));

const UNITLESS = /^(-(webkit|moz|ms|o)-)?(animation-iteration-count|aspect-ratio|border-image-(outset|slice|width)|box-(flex|flex-group|ordinal-group)|column-count|columns|flex(-grow|-positive|-shrink|-negative|-order)?|grid-(area|(row|column)(-end|-span|-start)?)|font-weight|line-clamp|line-height|opacity|order|orphans|scale|tab-size|widows|z-index|zoom|(fill|flood|stop|stroke)-opacity|stroke-(dasharray|dashoffset|miterlimit|width))$/;

const styled = /* @__PURE__ */ new WeakMap();

function restyle(n, v) {
  const now = new Set();
  for (const key in v) {
    const x = v[key];
    if (x == null || typeof x === 'boolean' || x === '') continue;
    const name = key.startsWith('--') ? key : key.replace(/[A-Z]/g, (l) => '-' + l.toLowerCase()).replace(/^ms-/, '-ms-');
    n.style.setProperty(name, typeof x === 'number' && x && !key.startsWith('--') && !UNITLESS.test(name) ? x + 'px' : String(x));
    now.add(name);
  }
  for (const name of styled.get(n) || []) if (!now.has(name)) n.style.removeProperty(name);
  styled.set(n, now);
}

export const style = (n, get) => effect(() => {
  const v = init(get());
  if (typeof v === 'string') set(n, 'style', v);
  else restyle(n, v);
});

/** A ref; `live` gives one that can change. */
export function ref(n, r, live) {
  let undo;
  let at;
  const mine = (fn) => {
    const prev = giving;
    giving = at;
    try {
      fn();
    } finally {
      giving = prev;
    }
  };
  const drop = () => {
    const fn = undo;
    undo = null;
    if (fn) mine(fn);
  };
  const give = (to) => mine(() => {
    if (typeof to === 'function') {
      const end = to(n);
      undo = typeof end === 'function' ? end : () => to(null);
    } else if (to) {
      to.current = n;
      undo = () => {
        if (to.current === n) to.current = null;
      };
    }
  });
  // The last one is taken back before any new one is given.
  if (live) {
    at = effect(() => {
      const to = live();
      untrack(drop);
      attach(() => give(to));
    });
  } else attach(() => give(r));
  own(drop);
}

export const focused = (n, get) => attach(() => {
  if (untrack(() => init(get()))) queueMicrotask(() => n.isConnected && n.focus());
});

/** dangerouslySetInnerHTML: what the server sent stays at first. */
export function html(n, get, fresh) {
  effect(() => {
    const v = init(get());
    const s = v && v.__html != null ? String(v.__html) : '';
    if (fresh && n.innerHTML !== s) n.innerHTML = s;
    fresh = true;
  });
}

/** Long HTML that the page's script leaves to the document. */
export function lazyHTML(n, load) {
  if (!n.firstChild) load().then((m) => { if (!n.firstChild) n.innerHTML = m.default; });
}

// Events: one listener for each type on the root. The handlers of an event
// run from its target up, then what they changed is shown.

let events = 0;
let muted = false;

function dress(e) {
  if (e.nativeEvent) return;
  e.nativeEvent = e;
  e.isDefaultPrevented = () => e.defaultPrevented;
  e.isPropagationStopped = () => e.cancelBubble;
  e.persist = () => {};
  e.isPersistent = () => true;
}

/** A listener of the element itself. */
export function listen(n, type, fn, later) {
  n.addEventListener(type, (e) => {
    if (muted) return;
    if (!later) events++;
    if (DRESS) dress(e);
    try {
      fn(e);
    } finally {
      if (!later) settle(n, type);
    }
  });
}

/** A handler that asks for the type, which React has another name for. */
export const typed = (type, fn) => (e) => {
  Object.defineProperty(e, 'type', { configurable: true, value: type });
  try {
    fn(e);
  } finally {
    delete e.type;
  }
};

// Runs the handlers of `key` for an event, in order.
function emit(e, path, key) {
  for (const at of path) {
    if (e.cancelBubble) return;
    const h = at.$k && at.$k[key];
    if (h) {
      Object.defineProperty(e, 'currentTarget', { configurable: true, value: at });
      attempt(() => h(e));
    }
  }
}

function pathOf(e) {
  const path = [];
  for (let at = e.target; at; at = at.parentNode) path.push(at);
  return path;
}

export function on(n, type, fn, later) {
  if (!NESTED) return listen(n, type, fn, later);
  (n.$k ||= {})[type] = fn;
  const root = document.getElementById('root') || document.body;
  const types = (root.$t ||= {});
  if (types[type]) return;
  types[type] = 1;
  root.addEventListener(type, (e) => {
    if (muted) return;
    if (!later) events++;
    if (DRESS) dress(e);
    const path = pathOf(e);
    emit(e, path, type);
    // onChange comes after the events it is made of.
    emit(e, path, type + '*');
    delete e.currentTarget;
    // The runtime of a unit listens on the root too.
    if (MIXED && e.cancelBubble) e.stopImmediatePropagation();
    if (!later) settle(e.target, type);
  });
}

// The end of an event: what it changed is shown, and a field goes back to
// what the state says.
function settle(n, type) {
  if (--events) return;
  if (EFFECTS) sync = mode > 0;
  if (mode) flush();
  if (n && n.$r && type === (n.localName === 'select' ? 'change' : /^(checkbox|radio)$/.test(n.type) ? 'click' : 'input')) n.$r();
}

/** A handler for the way down to the target. */
export function capture(n, type, fn, later) {
  (n.$k ||= {})[type + '$'] = fn;
  const root = document.getElementById('root') || document.body;
  const types = (root.$t ||= {});
  if (types[type + '$']) return;
  types[type + '$'] = 1;
  root.addEventListener(type, (e) => {
    if (muted) return;
    if (!later) events++;
    if (DRESS) dress(e);
    emit(e, pathOf(e).reverse(), type + '$');
    delete e.currentTarget;
    // The field waits for the way up.
    if (!later) settle(null, type);
  }, true);
}

/** A handler of the last render. */
export const late = (get) => (e) => {
  const fn = get();
  if (fn) fn(e);
};

/** onChange: once for each change of the value. */
export function change(n, fn, key = 'value') {
  n.$v ??= n[key];
  onChange(n, key === 'value' ? 'input' : 'click', (e) => {
    if (n.$v === n[key]) return;
    n.$v = n[key];
    fn(e);
  });
}

/** The same for what has a `change` event of its own. */
export const changes = (n, fn) => onChange(n, 'change', fn);

function onChange(n, type, fn) {
  if (NESTED) {
    on(n, type, n.$k && n.$k[type]);
    n.$k[type + '*'] = fn;
  } else listen(n, type, fn);
}

/** A radio button: the others of its group change with it. */
export function radio(n) {
  const show = n.$r;
  n.$c = show;
  n.$r = () => {
    for (const o of n.name ? document.getElementsByName(n.name) : [n]) {
      if (o.type !== 'radio' || o.form !== n.form) continue;
      o.$v = o.checked;
      if (o.$c) o.$c();
    }
  };
}

/** A select that shows a value (`fresh`: false for one of the server's). */
export function select(n, get, once, fresh) {
  const all = () => [...n.options];
  let typed = !once && !fresh && all().some((o) => o.selected !== o.defaultSelected) && all().some((o) => o.defaultSelected);
  const show = () => {
    const v = init(get());
    if (v == null || typed) return;
    if (n.multiple) {
      const want = [].concat(v).map(String);
      all().forEach((o) => { o.selected = want.includes(o.value); });
      return;
    }
    const o = all().find((x) => x.value === String(v)) || (!once && all().find((x) => !x.disabled));
    if (o) o.selected = true;
  };
  if (once) {
    if (fresh) untrack(show);
    return;
  }
  effect(show);
  typed = false;
  n.$r = () => untrack(show);
}

/** What a field starts with, and goes back to when its form is reset. */
export const starts = (n, key, get) => {
  effect(() => {
    const v = init(get());
    n[key] = key === 'defaultChecked' ? !!v : v == null ? '' : String(v);
  });
  caret(n);
};

/** A field from HTML has its caret at the start, one from React at the end. */
export function caret(n) {
  const v = n.value;
  if (!v || document.activeElement === n || /^(checkbox|radio|file)$/.test(n.type)) return;
  if (n.localName === 'textarea') return n.setSelectionRange(0, 0);
  n.value = '';
  n.value = v;
}

/** A field that shows a value: it goes back to it after a change. */
export function value(n, get) {
  let first = n.value !== n.defaultValue;
  const show = () => {
    const v = init(get());
    if (v == null) return;
    const s = (n.$v = String(v));
    // What the visitor typed before the page was live stays.
    if (!first && n.value !== s) n.value = s;
    if ((n.defaultValue !== s || (!s && n.type !== 'textarea' && !n.hasAttribute('value'))) && (n.type !== 'number' || document.activeElement !== n)) n.defaultValue = s;
  };
  effect(show);
  caret(n);
  first = false;
  n.$r = () => untrack(show);
}

export function checked(n, get) {
  let first = n.checked !== n.defaultChecked;
  const show = () => {
    const v = init(get());
    if (v == null) return;
    n.$v = !!v;
    if (!first) n.checked = !!v;
  };
  effect(show);
  first = false;
  n.$r = () => untrack(show);
}

// Props that are only known when the page runs.

const has = (o, key) => Object.prototype.propertyIsEnumerable.call(o, key);

/** Objects in one: the last that has a key gives it. */
function merged(parts, omit = []) {
  const source = (key) => {
    if (omit.includes(key)) return;
    for (let i = parts.length; i--;) {
      const p = parts[i]();
      if (p != null && has(p, key)) return p;
    }
  };
  return new Proxy({}, {
    get: (_, key) => source(key)?.[key],
    has: (_, key) => source(key) !== undefined,
    ownKeys: () => [...new Set(parts.flatMap((p) => Object.keys(p() ?? {})))].filter((k) => !omit.includes(k)),
    getOwnPropertyDescriptor: (_, key) => source(key) && { configurable: true, enumerable: true, get: () => source(key)?.[key] },
  });
}

export const rest = (src, omit) => merged([() => src], omit);
export const live = (get) => merged([get]);
export const all = (...parts) => merged(parts.map((p) => () => p));

/** An object with its getters, which are functions, as properties. */
export function gets(o) {
  for (const key in o) {
    const get = o[key];
    if (typeof get === 'function' && !/^(on[A-Z]|ref$)/.test(key)) Object.defineProperty(o, key, { get });
  }
  return o;
}

const ALONE = /^(scroll|scrollend|load|error|abort|cancel|close|invalid|toggle|beforetoggle|(mouse|pointer)(enter|leave)|canplay|canplaythrough|durationchange|emptied|ended|loadeddata|loadedmetadata|loadstart|pause|play|playing|progress|ratechange|resize|seeked|seeking|stalled|suspend|timeupdate|volumechange|waiting)$/;
const NATIVE = { doubleclick: 'dblclick', focus: 'focusin', blur: 'focusout' };

/**
 * Props of an element that are in an object: see `all`. `free`: what is checked
 * at first can change without them.
 */
export function spread(n, view, fresh, free) {
  const bound = new Set();
  let had = [];
  effect(() => {
    const keys = Object.keys(view).filter((k) => k !== 'children' && k !== 'key');
    for (const key of had) if (!keys.includes(key)) prop(n, key, undefined);
    had = [];
    for (const key of keys) {
      const get = () => view[key];
      if (bound.has(key)) continue;
      if (/^on[A-Z]/.test(key)) {
        bound.add(key);
        untrack(() => react(n, key.slice(2).toLowerCase(), late(get)));
      } else if (key === 'ref') {
        bound.add(key);
        untrack(() => ref(n, 0, get));
      } else if (key === 'dangerouslySetInnerHTML') {
        bound.add(key);
        html(n, get, fresh);
      } else if (free && key === 'checked') {
        bound.add(key);
        if (fresh) n.defaultChecked = view[key];
      } else if (/^(value|checked)$/.test(key) && /^(input|textarea|select)$/.test(n.localName)) {
        bound.add(key);
        if (n.localName === 'select') select(n, get, false, fresh);
        else (key === 'value' ? value : checked)(n, get);
        if (n.type === 'radio') radio(n);
      } else {
        had.push(key);
        prop(n, key, get());
      }
    }
  });
}

function react(n, name, fn) {
  const down = name.endsWith('capture') && !name.endsWith('pointercapture');
  if (down) name = name.slice(0, -7);
  const type = NATIVE[name] || name;
  const later = /move$|o(ver|ut)$|^wheel$|^scroll/.test(type);
  if (name === 'change') {
    if (n.localName === 'select' || n.type === 'file') changes(n, fn);
    else {
      change(n, fn, /^(checkbox|radio)$/.test(n.type) ? 'checked' : 'value');
      if (n.type === 'radio') radio(n);
    }
  } else if (down) capture(n, type, fn, later);
  else if (ALONE.test(type)) listen(n, type, fn, later);
  else on(n, type, fn, later);
}

function prop(n, key, v) {
  if (key === 'className' || key === 'class') {
    reclass(n, v);
  } else if (key === 'style' && typeof v !== 'string') restyle(n, v);
  else if (/^default(Value|Checked)$/.test(key)) n[key] = key === 'defaultChecked' ? !!v : v == null ? '' : String(v);
  else if (/^(href|src|action|formAction)$/.test(key)) reurl(n, key, v);
  else {
    const name = key === 'htmlFor' ? 'for' : key;
    set(n, name, /^(aria|data)-/.test(name) && typeof v === 'boolean' ? String(v) : v);
  }
}

/** The address of a <Link>; the server wrote the marks of its anchor. */
export function link(n, props, fresh) {
  const marks = fresh ? linkMarks(props) : {};
  for (const key in marks) n.setAttribute(key, marks[key]);
  effect(() => {
    const v = props.href;
    const own = props.basePath === false;
    reurl(n, 'href', typeof v === 'string' && !own ? withBase(linkRoute(v)) : v);
  });
}

const OPTIONS = ['href', 'children', 'prefetch', 'replace', 'scroll', 'basePath', 'passHref'];

/** A <Link> whose props are in an object. */
export function links(n, view, fresh) {
  link(n, view, fresh);
  spread(n, rest(view, OPTIONS), fresh);
}

/** An icon: its picture is in the document, or made from `asset`. */
export function icon(c, asset) {
  return c.f ? put(c, draw(asset)) : next(c);
}

// The build puts the pictures here that a name can stand for.
const iconAssets = new Map();

const draw = (asset) => {
  if (!asset || typeof asset !== 'object') return document.createElement('span');
  const n = copy('<svg>' + asset[1] + '</svg>').firstChild;
  for (const key in asset[0]) n.setAttribute(key, asset[0][key]);
  return n;
};

/**
 * An icon with a name that can change: it is another element then, and `bind`
 * gives that its attributes. The server sends an empty one when it does not
 * know the name.
 */
export function iconNamed(c, get, bind) {
  let n = c.f ? null : next(c);
  let had;
  let end;
  effect(() => {
    const v = init(get());
    const asset = (v && typeof v === 'object' ? v : iconAssets.get(v)) || null;
    if (asset === had) {
      if (!TRACK) show(end);
      return;
    }
    if (had !== undefined || !n || (n.localName === 'svg') !== !!asset) {
      const to = draw(asset);
      if (n) n.replaceWith(to);
      else put(c, to);
      n = to;
    }
    had = asset;
    if (TRACK && end) end();
    end = scoped(() => bind(n));
  });
  own(() => end());
}

/** Highlighted code: the server's colours stay until the code changes. */
export function highlight(n, props, fresh) {
  const code = n.firstElementChild;
  let had;
  effect(() => {
    const text = str(props.children).trim();
    const { lang } = props;
    const lines = props.highlight;
    // The build leaves out a text that only the document needs.
    if (had !== undefined || fresh || (text && code.textContent !== text)) {
      set(n, 'class', lang ? 'chroma' : null);
      set(code, 'class', lang ? 'language-' + lang : null);
      set(n, 'data-highlight-lines', lines || null);
      if (text !== had) code.textContent = text;
    }
    had = text;
  });
}

// Parts: markup that comes and goes.

export const part = (html, fn, get) => ({ html, fn, get });

/** What children are, for a component that tests them. */
export function kids(v) {
  while (v && v.get) v = v.get();
  return v;
}

const templates = /* @__PURE__ */ new Map();

function copy(html) {
  let t = templates.get(html);
  if (!t) {
    templates.set(html, (t = document.createElement('template')));
    const svg = html.startsWith('<!svg>');
    t.innerHTML = svg ? '<svg>' + html.slice(6) + '</svg>' : html;
    if (svg) t.content.firstChild.replaceWith(...t.content.firstChild.childNodes);
  }
  return document.importNode(t.content, true);
}

function place(v, c) {
  while (typeof v === 'function') v = v();
  if (Array.isArray(v)) v.forEach((x) => place(x, c));
  else if (!v || !v.fn) {
    if ((v = str(v))) {
      if (c.f) put(c, document.createTextNode(v));
      else literal(c, v);
    }
  } else if (c.f) {
    const f = copy(v.html);
    v.fn({ p: f, n: f.firstChild, f: true });
    put(c, f);
  } else v.fn(c);
}

/** Shows what `get` gives: a part, text, or nothing. */
export function region(c, get) {
  let start;
  let stop;
  let prev;
  let end;
  effect(() => {
    const v = init(get());
    if (start && v === prev) {
      if (!TRACK) show(end);
      return;
    }
    prev = v;
    if (!start) {
      start = mark(c);
      end = scoped(() => place(v, c));
      stop = mark(c);
      return;
    }
    if (TRACK) end();
    muted = true;
    while (start.nextSibling !== stop) start.nextSibling.remove();
    muted = false;
    end = scoped(() => place(v, { p: stop.parentNode, n: stop, f: true }));
  });
  own(() => end());
}

/** Markup that is made anew when its key changes. */
export function keyed(c, key, p) {
  let at;
  let now;
  region(c, () => {
    const k = key();
    if (!now || !Object.is(k, at)) now = { ...p };
    at = k;
    return now;
  });
}

// Units: components on the runtime, in markup without it. Their code comes
// with the runtime once the page is live, and takes over the nodes that the
// server sent for them. `u.m` is what the runtime gives (unitOf).

const units = [];
let flushUnits;
let handleUnit;
// For what a unit has as its children: where it is among its components.
let around = null;

export function lazy(load, late) {
  const u = { load: () => (u.p ||= load().then((m) => { u.m = m.default; })) };
  if (!late) units.push(u);
  return u;
}

/** The action of a form, or of a button: an address, or a function. */
export function action(n, u, get) {
  const at = owner;
  let bound;
  const bind = () => {
    if (at && at.dead) return;
    const [read, write] = u.m.signal();
    within(null, at, () => effect(() => {
      const v = get();
      write(() => v);
    }));
    u.m.bind(read)(n);
  };
  effect(() => {
    const v = get();
    if (bound) return;
    if (typeof v === 'function') {
      bound = true;
      u.load().then(bind);
    } else reurl(n, n.localName === 'form' ? 'action' : 'formaction', v);
  });
}

/**
 * A unit has one element, or any number before the last ones of its parent
 * (`after`: how many those are).
 */
export function unit(c, u, props, after) {
  const start = mark(c);
  if (!c.f && after == null) next(c);
  else if (!c.f) {
    let n = null;
    while (after) {
      n = n ? n.previousSibling : c.p.lastChild;
      if (n.nodeType === 1) after--;
    }
    c.n = n;
  }
  const stop = mark(c);
  const at = around;
  const fresh = c.f;
  let end;
  let dead;
  const run = () => {
    if (dead) return;
    flushUnits = u.m.flush;
    handleUnit = u.m.error;
    end = scoped(() => {
      if (u.m.ids) u.m.ids(serverIds, nextId);
      own(u.m.at(given(props, u.m, fresh), { parent: start.parentNode, next: start.nextSibling, end: stop }, at));
    });
  };
  own(() => {
    dead = true;
    if (end) end();
  });
  if (u.m) run();
  else u.load().then(run);
}

// The props a unit gets: what a getter reads here is state there.
function given(props, m, fresh) {
  const out = {};
  const had = new Set();
  const wrap = (v) => (Array.isArray(v) && v.some((x) => x && x.fn) ? v.map(wrap) : v && v.fn ? slot(v, m, had, fresh) : v);
  for (const [key, d] of Object.entries(Object.getOwnPropertyDescriptors(props))) {
    if (!d.get) {
      out[key] = wrap(d.value);
      continue;
    }
    const [get, set] = m.signal();
    effect(() => {
      const v = wrap(props[key]);
      untrack(() => set(() => v));
    });
    Object.defineProperty(out, key, { get, enumerable: true, configurable: true });
  }
  return out;
}

// Markup for a unit, as an object both runtimes place. The first time it is
// where the server has it, when the unit is.
function slot(v, m, had, fresh) {
  const run = (c) => {
    const d = { p: c.parent, n: c.next, f: fresh || had.has(v) || !c.next || c.next === c.end };
    had.add(v);
    const prev = around;
    around = m.owner();
    try {
      // The runtime ends what belongs to a node that it takes out.
      const at = mark(d);
      m.cleanup(untrack(() => scoped(() => place(v, d))), at);
    } finally {
      around = prev;
    }
    if (!d.f) c.next = d.n;
  };
  return {
    __ka: 1,
    place: run,
    adopt: run,
    mount() {
      const parent = document.createDocumentFragment();
      run({ parent, next: null, end: null });
      return parent;
    },
  };
}

// Lists. The server puts the rows between two comments.

function rowsOf(c) {
  if (c.f) return [[], mark(c), mark(c)];
  let start = c.n;
  while (start.nodeType !== 8 || !start.data.startsWith('k:')) start = start.nextSibling;
  const nodes = [];
  let n = start.nextSibling;
  for (; n.data !== '/' + start.data; n = n.nextSibling) if (n.nodeType === 1) nodes.push(n);
  c.n = n.nextSibling;
  return [nodes, start, n];
}

function keysOf(items, key) {
  const seen = new Map();
  return items.map((item, i) => {
    let k = key && key(item, i);
    k = k == null ? i : typeof k === 'object' ? k : '$' + k;
    const n = seen.get(k) || 0;
    seen.set(k, n + 1);
    return n ? '!' + n + ':' + k : k;
  });
}

const array = (v) => (v == null ? [] : Array.isArray(v) ? v : [...v]);

/** The rows of an element that has all of them: `read` gives the item of one. */
export function sift(n, read, items) {
  const all = [...n.children];
  const rows = new Map(all.map((row) => [read(row), row]));
  const given = [...rows.keys()];
  effect(() => {
    const now = items(given).map((item) => rows.get(item));
    const stay = new Set(now);
    for (const row of all) if (!stay.has(row)) row.remove();
    let at = n.firstElementChild;
    for (const row of now) {
      if (row === at) at = at.nextElementSibling;
      else n.insertBefore(row, at);
    }
  });
}

/** Rows that only depend on their item, of items that never change. */
export function pick(c, items, key, html, row) {
  const [nodes, start, stop] = rowsOf(c);
  let rows;
  effect(() => {
    const all = array(items());
    const keys = keysOf(all, key);
    rows ||= new Map(nodes.map((n, i) => [keys[i], n]));
    const now = all.map((item, i) => {
      let n = rows.get(keys[i]);
      if (!n) {
        const f = copy(html);
        rows.set(keys[i], (n = f.firstChild));
        row(() => item)({ p: f, n, f: true });
      }
      return n;
    });
    const stay = new Set(now);
    for (let n = start.nextSibling, after; n !== stop; n = after) {
      after = n.nextSibling;
      if (!stay.has(n)) n.remove();
    }
    let at = start.nextSibling;
    for (const n of now) {
      if (n === at) at = at.nextSibling;
      else stop.parentNode.insertBefore(n, at);
    }
  });
}

/** A keyed list. A row is one element; it gets its item and index as getters. */
export function list(c, items, key, html, row) {
  const [nodes, start, stop] = rowsOf(c);
  let rows = nodes.map((n) => ({ n }));
  let first = true;
  const bind = (r, item, i, f) => {
    r.end = scoped(() => {
      const [get, setItem] = signal(item);
      const [index, setIndex] = signal(i);
      r.set = (x, at) => {
        setItem(() => x);
        setIndex(at);
      };
      row(get, index)({ p: r.n.parentNode, n: r.n, f });
    });
  };
  effect(() => {
    const all = array(items());
    const keys = keysOf(all, key);
    untrack(() => {
      if (first) rows.forEach((r, i) => { r.k = keys[i]; });
      const old = new Map(rows.map((r, i) => [r.k, [r, i]]));
      const from = [];
      const next = all.map((item, i) => {
        const had = old.get(keys[i]);
        from[i] = had ? had[1] : -1;
        if (had) {
          old.delete(keys[i]);
          if (first) bind(had[0], item, i, false);
          else had[0].set(item, i);
          return had[0];
        }
        const f = copy(html);
        const r = { k: keys[i], n: f.firstChild };
        bind(r, item, i, true);
        return r;
      });
      first = false;
      rows = next;
      muted = true;
      old.forEach(([r]) => {
        if (r.end) r.end();
        r.n.remove();
      });
      const stay = longest(from);
      const parent = stop.parentNode;
      const restore = focus(parent);
      // In order: a select picks the first option it gets.
      let at = start.nextSibling;
      next.forEach((r, i) => {
        if (stay.has(i) || r.n === at) at = r.n.nextSibling;
        else parent.insertBefore(r.n, at);
      });
      if (restore) restore();
      muted = false;
    });
  });
  own(() => rows.forEach((r) => r.end()));
}

/** The same for rows that may be any nodes: each is between two comments. */
export function lists(c, items, key, html, row) {
  const comment = () => document.createComment('');
  let start;
  let stop;
  let rows = [];
  if (c.f) {
    start = mark(c);
    stop = mark(c);
  } else {
    start = c.n;
    while (start.nodeType !== 8 || !start.data.startsWith('k:')) start = start.nextSibling;
    let n = start.nextSibling;
    while (n.data !== '/' + start.data) {
      const r = {};
      if (n.nodeType === 8 && n.data.startsWith(start.data + ':')) {
        r.a = r.b = n;
        while (r.b.data !== '/' + n.data) r.b = r.b.nextSibling;
      } else {
        r.a = n.parentNode.insertBefore(comment(), n);
        n.after((r.b = comment()));
      }
      rows.push(r);
      n = r.b.nextSibling;
    }
    stop = n;
    c.n = n.nextSibling;
  }
  let first = true;
  const nodes = (r) => {
    const all = [];
    for (let n = r.a; n !== r.b; n = n.nextSibling) all.push(n);
    return [...all, r.b];
  };
  const bind = (r, item, i, f) => {
    r.end = scoped(() => {
      const [get, setItem] = signal(item);
      const [index, setIndex] = signal(i);
      r.set = (x, at) => {
        setItem(() => x);
        setIndex(at);
      };
      row(get, index)({ p: r.a.parentNode, n: r.a.nextSibling, f });
    });
  };
  effect(() => {
    const all = array(items());
    const keys = keysOf(all, key);
    untrack(() => {
      if (first) rows.forEach((r, i) => { r.k = keys[i]; });
      const old = new Map(rows.map((r, i) => [r.k, [r, i]]));
      const from = [];
      const next = all.map((item, i) => {
        const had = old.get(keys[i]);
        from[i] = had ? had[1] : -1;
        if (had) {
          old.delete(keys[i]);
          if (first) bind(had[0], item, i, false);
          else had[0].set(item, i);
          return had[0];
        }
        const f = copy(html);
        const r = { k: keys[i], a: comment(), b: comment() };
        f.prepend(r.a);
        f.append(r.b);
        bind(r, item, i, true);
        return r;
      });
      first = false;
      rows = next;
      muted = true;
      old.forEach(([r]) => {
        if (r.end) r.end();
        for (const n of nodes(r)) n.remove();
      });
      const stay = longest(from);
      const parent = stop.parentNode;
      const restore = focus(parent);
      let at = start.nextSibling;
      next.forEach((r, i) => {
        if (stay.has(i) || r.a === at) at = r.b.nextSibling;
        else for (const n of nodes(r)) parent.insertBefore(n, at);
      });
      if (restore) restore();
      muted = false;
    });
  });
  own(() => rows.forEach((r) => r.end()));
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

// The page.

/** A component as a part: what an entry gives a layout as its children. */
export const el = (type, props) => part('', (c) => {
  if (MIXED && type.load) unit(c, type, props || {});
  else type(props || {})(c);
});

// The first page comes from the document; its root says how many elements it
// has. With others, a script has changed it already.
let loaded;

export function hydrateRoot(Component, props, id) {
  const n = document.getElementById(id);
  const count = !loaded && n.dataset.krateNodes;
  loaded = true;
  if (!count || +count === n.getElementsByTagName('*').length) return start(n, Component, props);
  import('krate:repair').then((m) => m.repair(n)).catch(() => {}).then((end) => {
    start(n, Component, props);
    if (end) end();
  });
}

function start(n, Component, props) {
  rendering++;
  try {
    const end = scoped(() => {
      const v = Component(props);
      // With layouts, the entry's root gives a part.
      (v.fn || v)({ p: n, n: n.firstChild });
    });
    if (TRACK) n.$end = end;
    else shows = end;
    attachAll();
    // What is not shown yet can wait.
    if (MIXED) (self.requestIdleCallback || setTimeout)(() => units.forEach((u) => u.load()));
  } finally {
    rendering--;
  }
}

export function disposeNode(n) {
  if (!TRACK) shows = [];
  else if (n.$end) n.$end();
  n.$end = null;
}
