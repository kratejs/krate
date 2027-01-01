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

// The build turns this off when no code has an effect.
const EFFECTS = true;
// And this one for small pages: after a change everything that shows state
// looks at it, so nothing has to keep who reads what. What was made in a
// region is looked at, and forgotten, with the region.
const TRACK = true;
// Off when no element with a handler is in another one.
const NESTED = true;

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
    else if (!e.queued) {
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
    if (EFFECTS && needed.size && !Object.is(shown, value)) {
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
      schedule(rendering || events || (EFFECTS && committing));
    },
  ];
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
  const prev = [comp, seen];
  comp = e.comp;
  seen = null;
  unlink(e);
  rendering++;
  try {
    within(e, null, e.fn);
  } finally {
    rendering--;
    [comp, seen] = prev;
  }
}

function effect(fn) {
  if (!TRACK) {
    fn();
    shows.push(fn);
    return;
  }
  const e = { id: ids++, fn, from: new Set(), comp };
  own(() => {
    e.dead = true;
    unlink(e);
  });
  run(e);
}

// What holds an effect was made before it, and runs before it.
function flush() {
  if (EFFECTS) flushPassive();
  mode = 0;
  token++;
  if (!TRACK) show(shows);
  for (let pass = 0; TRACK && queue.length; pass++) {
    const all = queue.sort((a, b) => a.id - b.id);
    queue = [];
    for (const e of all) {
      e.queued = false;
      if (pass > 99) e.dead = true;
      if (!e.dead) attempt(() => run(e));
    }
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
  if (EFFECTS) commitEffects();
}

function attempt(fn) {
  try {
    fn();
  } catch (error) {
    reportError(error);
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

export const same = (fn) => fn;
export const onCleanup = own;

export function onMount(fn) {
  let dead;
  own(() => { dead = true; });
  queueMicrotask(() => dead || untrack(fn));
}

export function effects(fn, deps, phase) {
  const x = { fn, phase };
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
    cleanups.push(fn);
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
      });
    }
    for (const x of hooks) if (x.phase === 'layout') attempt(() => undo(x));
  }
  const all = order.flat();
  for (const x of all) if (x.phase === 'layout') attempt(() => setup(x));
  for (const x of all) {
    if (x.phase === 'passive') {
      undo(x);
      const at = { epoch };
      setups.push(() => setup(x, at));
      passive();
    }
  }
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
  return () => all.forEach((end) => end());
}

// The cursor.

/** The next element. */
export function next(c) {
  let n = c.n;
  while (n.nodeType !== 1) n = n.nextSibling;
  c.n = n.nextSibling;
  return n;
}

export function skip(c, count) {
  while (count--) next(c);
}

export const into = (c, n) => ({ p: n, n: n.firstChild, f: c.f });

const put = (c, n) => c.p.insertBefore(n, c.n);
const mark = (c) => put(c, document.createComment(''));

const str = (v) => (typeof v === 'function' ? str(v()) : v == null || typeof v === 'boolean' ? '' : Array.isArray(v) ? v.map(str).join('') : String(v));

/** Goes past text that is part of the HTML, and may have been joined. */
export function literal(c, s) {
  const n = c.n;
  if (n && n.nodeType === 3) {
    if (n.data.length > s.length) n.splitText(s.length);
    c.n = n.nextSibling;
  }
  return n;
}

export function text(c, get) {
  let n;
  effect(() => {
    const s = str(get());
    if (!n) {
      n = c.n;
      if (c.f || !s || !n || n.nodeType !== 3) n = put(c, document.createTextNode(s));
      else literal(c, s);
    }
    if (n.data !== s) n.data = s;
  });
}

/** The text of an element that has nothing else. */
export function only(n, get) {
  effect(() => {
    const s = str(get());
    if (n.textContent !== s) n.textContent = s;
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

export const url = (n, name, get) => effect(() => {
  const v = init(get());
  set(n, name, SCRIPT.test(v) ? "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')" : v);
});

export const cls = (n, get) => effect(() => {
  const v = init(get());
  const s = v == null || v === false ? '' : String(v);
  if ((n.getAttribute('class') || '') !== s) n.setAttribute('class', s);
});

const UNITLESS = /^(-(webkit|moz|ms|o)-)?(animation-iteration-count|aspect-ratio|border-image-(outset|slice|width)|box-(flex|flex-group|ordinal-group)|column-count|columns|flex(-grow|-positive|-shrink|-negative|-order)?|grid-(area|(row|column)(-end|-span|-start)?)|font-weight|line-clamp|line-height|opacity|order|orphans|scale|tab-size|widows|z-index|zoom|(fill|flood|stop|stroke)-opacity|stroke-(dasharray|dashoffset|miterlimit|width))$/;

export function style(n, get) {
  let had = new Set();
  effect(() => {
    const v = init(get());
    if (typeof v === 'string') return set(n, 'style', v);
    const now = new Set();
    for (const key in v) {
      const x = v[key];
      if (x == null || typeof x === 'boolean' || x === '') continue;
      const name = key.startsWith('--') ? key : key.replace(/[A-Z]/g, (l) => '-' + l.toLowerCase()).replace(/^ms-/, '-ms-');
      n.style.setProperty(name, typeof x === 'number' && x && !key.startsWith('--') && !UNITLESS.test(name) ? x + 'px' : String(x));
      now.add(name);
    }
    for (const name of had) if (!now.has(name)) n.style.removeProperty(name);
    had = now;
  });
}

export function ref(n, r) {
  r.current = n;
  own(() => {
    if (r.current === n) r.current = null;
  });
}

// Events: one listener for each type on the root. The handlers of an event
// run from its target up, then what they changed is shown.

let events = 0;
let muted = false;

export function on(n, type, fn, later) {
  if (!NESTED) {
    n.addEventListener(type, (e) => {
      if (muted) return;
      if (!later) events++;
      try {
        fn(e);
      } finally {
        if (!later) settle(n);
      }
    });
    return;
  }
  (n.$k ||= {})[type] = fn;
  const root = document.getElementById('root') || document.body;
  const types = (root.$t ||= {});
  if (types[type]) return;
  types[type] = 1;
  root.addEventListener(type, (e) => {
    if (muted) return;
    if (!later) events++;
    for (let at = e.target; at && !e.cancelBubble; at = at.parentNode) {
      const h = at.$k && at.$k[type];
      if (h) {
        Object.defineProperty(e, 'currentTarget', { configurable: true, value: at });
        attempt(() => h(e));
      }
    }
    delete e.currentTarget;
    if (!later) settle(e.target);
  });
}

// The end of an event: what it changed is shown, and a field goes back to
// what the state says.
function settle(n) {
  if (--events) return;
  if (EFFECTS) sync = mode > 0;
  if (mode) flush();
  if (n.$r) n.$r();
}

/** A handler of the last render. */
export const late = (get) => (e) => {
  const fn = get();
  if (fn) fn(e);
};

/** onChange: once for each change of the value. */
export function change(n, fn, key = 'value') {
  n.$v ??= n[key];
  on(n, key === 'value' ? 'input' : 'click', (e) => {
    if (n.$v === n[key]) return;
    n.$v = n[key];
    fn(e);
  });
}

/** A field from HTML has its caret at the start, one from React at the end. */
export function caret(n) {
  const v = n.value;
  if (!v || document.activeElement === n) return;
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
    if (n.defaultValue !== s && (n.type !== 'number' || document.activeElement !== n)) n.defaultValue = s;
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

// Parts: markup that comes and goes.

export const part = (html, fn) => ({ html, fn });

const templates = /* @__PURE__ */ new Map();

function copy(html) {
  let t = templates.get(html);
  if (!t) {
    templates.set(html, (t = document.createElement('template')));
    t.innerHTML = html;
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
  const [nodes, , stop] = rowsOf(c);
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
      for (let i = next.length, before = stop; i--; before = next[i].n) {
        if (!stay.has(i)) parent.insertBefore(next[i].n, before);
      }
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
export const el = (type, props) => part('', (c) => type(props || {})(c));

export function hydrateRoot(Component, props, id) {
  const n = document.getElementById(id);
  rendering++;
  try {
    const end = scoped(() => {
      const v = Component(props);
      // With layouts, the entry's root gives a part.
      (v.fn || v)({ p: n, n: n.firstChild });
    });
    if (TRACK) n.$end = end;
    else shows = end;
  } finally {
    rendering--;
  }
}

export function disposeNode(n) {
  if (!TRACK) shows = [];
  else if (n.$end) n.$end();
  n.$end = null;
}
