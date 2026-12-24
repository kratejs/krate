// The window: tasks, timers, frames, location and history, storage,
// observers, media queries and the small platform objects.

// Tasks and timers. The embedder owns the clock and calls `pump`; each call
// runs at most one task, and the embedder drains the job queue after it.

const tasks = [];
function queueTask(fn) {
  tasks.push(fn);
  n.wake();
}

let timerSeq = 0;
const timers = new Map();
const virtualClock = n.virtual() === 1;
let inTimer = false;

function setTimer(fn, delay, args, repeat) {
  const id = ++timerSeq;
  // The delay is a WebIDL long: whole milliseconds.
  delay = Math.trunc(Number(delay));
  if (!(delay > 0)) delay = 0;
  // Under a virtual clock a timer set from a timer callback is never due at
  // the same instant: the fake clocks of test tools give it a millisecond,
  // and a page that reschedules itself with no delay still lets time pass.
  if (delay === 0 && virtualClock && inTimer) delay = 1;
  if (typeof fn !== 'function') {
    const src = String(fn);
    // The script engine evaluates this source in the document realm.
    // oxlint-disable-next-line eslint/no-eval
    fn = () => (0, eval)(src);
  }
  timers.set(id, { id, fn, args, due: n.now() + delay, delay, repeat, seq: id });
  n.wake();
  return id;
}

function nextTimer() {
  let best = null;
  for (const t of timers.values()) {
    if (best === null || t.due < best.due || (t.due === best.due && t.seq < best.seq)) best = t;
  }
  return best;
}

function runTask(fn, args) {
  try {
    if (args !== undefined && args.length > 0) fn.apply(globalThis, args);
    else fn.call(globalThis);
  } catch (e) {
    reportError(e);
  }
}

// Runs one task that is due. Returns the delay to the next timer in
// milliseconds: 0 when more work is ready now, -1 when nothing is scheduled.
function pump() {
  if (tasks.length > 0) {
    runTask(tasks.shift());
  } else {
    const t = nextTimer();
    if (t !== null && t.due <= n.now()) {
      if (t.repeat) {
        t.due = Math.max(t.due + Math.max(t.delay, 1), n.now());
        t.seq = ++timerSeq;
      } else timers.delete(t.id);
      inTimer = true;
      runTask(t.fn, t.args);
      inTimer = false;
    }
  }
  if (tasks.length > 0) return 0;
  const t = nextTimer();
  return t === null ? -1 : Math.max(0, t.due - n.now());
}

let rafSeq = 0;
let rafQueue = new Map();
function requestAnimationFrame(fn) {
  const id = ++rafSeq;
  rafQueue.set(id, fn);
  n.requestFrame();
  return id;
}
function cancelAnimationFrame(id) {
  rafQueue.delete(id);
}

// What the document says of a CSS animation or transition.
function cssEvent(id, type, name, elapsedTime, pseudoElement) {
  const animation = type.startsWith('animation');
  const init = { bubbles: true, cancelable: true, elapsedTime, pseudoElement };
  init[animation ? 'animationName' : 'propertyName'] = name;
  const event = new (animation ? AnimationEvent : TransitionEvent)(type, init);
  event._trusted = true;
  dispatch(wrap(id), event, true);
}

// One frame: animation callbacks, then the observers that depend on layout.
// Returns whether a callback ran.
function frame() {
  let ran = false;
  if (frameAnimations !== null) frameAnimations();
  if (rafQueue.size > 0) {
    const now = n.now();
    const queue = rafQueue;
    rafQueue = new Map();
    inTimer = true;
    for (const fn of queue.values()) {
      ran = true;
      try {
        fn(now);
      } catch (e) {
        reportError(e);
      }
      n.drain();
    }
    inTimer = false;
  }
  if (waitingObservers.size > 0) wakeObservers();
  if (resizeObservers.size > 0) ran = deliverResize() || ran;
  if (intersectionObservers.size > 0) ran = deliverIntersections() || ran;
  return ran;
}

// What keeps the page busy: tasks, timers that are due soon, frames and
// requests. The embedder decides from this when a page is idle.
function pending() {
  const t = nextTimer();
  return [tasks.length, t === null ? -1 : Math.max(0, t.due - n.now()), rafQueue.size, fetches.size, resizeObservers.size + intersectionObservers.size, moduleLoads];
}

// URL, parsed by the engine's WHATWG URL parser.

const kUrl = Symbol('url');
class URL {
  constructor(input, base) {
    const parts = base === undefined ? n.urlParse(String(input)) : n.urlParse(String(input), String(base));
    if (parts === undefined) throw new TypeError(`Failed to construct 'URL': Invalid URL`);
    this[kUrl] = parts;
    this._search = null;
  }
  // The bytes are kept where the document and `fetch` find them.
  static createObjectURL(blob) {
    if (!(blob instanceof Blob)) throw new TypeError(`Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.`);
    const url = `blob:${locationOrigin()}/${crypto.randomUUID()}`;
    n.blobPut(url, blob.type, blob._bytes);
    return url;
  }
  static revokeObjectURL(url) {
    n.blobDrop(String(url));
  }
  static canParse(input, base) {
    return (base === undefined ? n.urlParse(String(input)) : n.urlParse(String(input), String(base))) !== undefined;
  }
  static parse(input, base) {
    try {
      return new URL(input, base);
    } catch {
      return null;
    }
  }
  _set(i, v) {
    const parts = n.urlSet(this[kUrl][0], i, String(v));
    if (parts !== undefined) this[kUrl] = parts;
    if (this._search !== null) this._search._reset(this[kUrl][8]);
  }
  get href() {
    return this[kUrl][0];
  }
  set href(v) {
    const parts = n.urlParse(String(v));
    if (parts === undefined) throw new TypeError('Invalid URL');
    this[kUrl] = parts;
    if (this._search !== null) this._search._reset(parts[8]);
  }
  get origin() {
    return this[kUrl][10];
  }
  get searchParams() {
    if (this._search === null) {
      this._search = new URLSearchParams(this[kUrl][8]);
      this._search._url = this;
    }
    return this._search;
  }
  toString() {
    return this[kUrl][0];
  }
  toJSON() {
    return this[kUrl][0];
  }
}
['protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'].forEach((name, k) => {
  Object.defineProperty(URL.prototype, name, {
    get() {
      return this[kUrl][k + 1];
    },
    set(v) {
      this._set(k + 1, v);
    },
    enumerable: true,
    configurable: true,
  });
});

const formEncode = (s) =>
  encodeURIComponent(s)
    .replace(/%20/g, '+')
    .replace(/[!'()~]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
const formDecode = (s) => {
  s = s.replace(/\+/g, ' ');
  try {
    return decodeURIComponent(s);
  } catch {
    return s.replace(/%([0-9a-fA-F]{2})/g, (_, h) => String.fromCharCode(parseInt(h, 16)));
  }
};

class URLSearchParams {
  constructor(init) {
    this._list = [];
    this._url = null;
    if (init === undefined || init === null) return;
    if (typeof init === 'string') this._reset(init);
    else if (init instanceof URLSearchParams) this._list = init._list.map((p) => [p[0], p[1]]);
    else if (typeof init[Symbol.iterator] === 'function') for (const [k, v] of init) this._list.push([String(k), String(v)]);
    else for (const k of Object.keys(init)) this._list.push([k, String(init[k])]);
  }
  _reset(query) {
    this._list = [];
    if (query.startsWith('?')) query = query.slice(1);
    for (const part of query.split('&')) {
      if (part === '') continue;
      const i = part.indexOf('=');
      this._list.push(i === -1 ? [formDecode(part), ''] : [formDecode(part.slice(0, i)), formDecode(part.slice(i + 1))]);
    }
  }
  _update() {
    if (this._url !== null) {
      const s = this.toString();
      const parts = n.urlSet(this._url[kUrl][0], 8, s);
      if (parts !== undefined) this._url[kUrl] = parts;
    }
  }
  get size() {
    return this._list.length;
  }
  append(k, v) {
    this._list.push([String(k), String(v)]);
    this._update();
  }
  delete(k, v) {
    k = String(k);
    this._list = this._list.filter((p) => !(p[0] === k && (v === undefined || p[1] === String(v))));
    this._update();
  }
  get(k) {
    k = String(k);
    const p = this._list.find((x) => x[0] === k);
    return p ? p[1] : null;
  }
  getAll(k) {
    k = String(k);
    return this._list.filter((x) => x[0] === k).map((x) => x[1]);
  }
  has(k, v) {
    k = String(k);
    return this._list.some((x) => x[0] === k && (v === undefined || x[1] === String(v)));
  }
  set(k, v) {
    k = String(k);
    v = String(v);
    const i = this._list.findIndex((x) => x[0] === k);
    if (i === -1) this._list.push([k, v]);
    else {
      this._list[i][1] = v;
      this._list = this._list.filter((x, j) => j <= i || x[0] !== k);
    }
    this._update();
  }
  sort() {
    this._list.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    this._update();
  }
  forEach(fn, thisArg) {
    for (const [k, v] of this._list) fn.call(thisArg, v, k, this);
  }
  keys() {
    return this._list.map((p) => p[0]).values();
  }
  values() {
    return this._list.map((p) => p[1]).values();
  }
  entries() {
    return this._list.map((p) => [p[0], p[1]]).values();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
  toString() {
    return this._list.map((p) => `${formEncode(p[0])}=${formEncode(p[1])}`).join('&');
  }
}

// Location and history. The session history belongs to the embedder: it
// outlives the document.

let currentUrl = new URL(n.url());
let readyState = 'loading';
let currentScript = null;
let historyState = null;
let scrollRestoration = 'auto';
{
  const s = n.histState();
  if (s !== undefined) {
    try {
      historyState = JSON.parse(s);
    } catch {}
  }
}
const locationHref = () => currentUrl.href;
const locationOrigin = () => currentUrl.origin;
const sansHash = (u) => u.href.slice(0, u.href.length - u.hash.length);

// Navigates the page: within the document for a fragment, otherwise the
// embedder loads another document.
function navigateTo(href, replace) {
  let next;
  try {
    next = new URL(href, documentTarget.baseURI);
  } catch {
    throw domError('SyntaxError', `Failed to set the 'href' property on 'Location': '${href}' is not a valid URL.`);
  }
  if (sansHash(next) === sansHash(currentUrl) && (next.hash !== '' || href.includes('#'))) {
    const old = currentUrl.href;
    if (next.href !== old) {
      n.histPush(next.href, 'null', replace ? 1 : 0);
      historyState = null;
      currentUrl = next;
      n.setUrl(next.href);
    }
    let fragment = next.hash.slice(1);
    try {
      fragment = decodeURIComponent(fragment);
    } catch {}
    const target = wrap(n.scrollToFragment(fragment));
    // The focus follows a fragment navigation: to the target when it can
    // take it, else back to the page.
    if (target !== null && n.focusable(target[kId]) === 1) target.focus({ preventScroll: true });
    else if (n.active() >= 0) n.blur();
    if (next.href !== old) {
      queueTask(() => dispatch(windowTarget, new HashChangeEvent('hashchange', { oldURL: old, newURL: next.href }), true));
    }
    return;
  }
  n.navigate(next.href, replace ? 1 : 0);
}

const location = {
  get href() {
    return currentUrl.href;
  },
  set href(v) {
    navigateTo(String(v), false);
  },
  get origin() {
    return currentUrl.origin;
  },
  get ancestorOrigins() {
    return [];
  },
  assign(url) {
    navigateTo(String(url), false);
  },
  replace(url) {
    navigateTo(String(url), true);
  },
  reload() {
    n.navigate(currentUrl.href, 1);
  },
  toString() {
    return currentUrl.href;
  },
};
for (const part of ['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
  Object.defineProperty(location, part, {
    get() {
      return currentUrl[part];
    },
    set(v) {
      const next = new URL(currentUrl.href);
      next[part] = v;
      navigateTo(next.href, false);
    },
    enumerable: true,
    configurable: true,
  });
}

function historyUrl(url, method) {
  if (url === undefined || url === null) return currentUrl;
  let next;
  try {
    next = new URL(String(url), documentTarget.baseURI);
  } catch {
    throw domError('SecurityError', `Failed to execute '${method}' on 'History': A history state object with URL '${url}' cannot be created in a document with origin '${currentUrl.origin}'.`);
  }
  if (next.origin !== currentUrl.origin) {
    throw domError('SecurityError', `Failed to execute '${method}' on 'History': A history state object with URL '${next.href}' cannot be created in a document with origin '${currentUrl.origin}' and URL '${currentUrl.href}'.`);
  }
  return next;
}

const history = {
  get length() {
    return n.histLen();
  },
  get state() {
    return historyState;
  },
  get scrollRestoration() {
    return scrollRestoration;
  },
  set scrollRestoration(v) {
    if (v === 'auto' || v === 'manual') {
      scrollRestoration = v;
      n.histMode(v === 'manual' ? 1 : 0);
    }
  },
  pushState(state, unused, url) {
    const next = historyUrl(url, 'pushState');
    const clone = structuredClone(state === undefined ? null : state);
    n.histPush(next.href, JSON.stringify(clone), 0);
    historyState = clone;
    currentUrl = next;
    n.setUrl(next.href);
  },
  replaceState(state, unused, url) {
    const next = historyUrl(url, 'replaceState');
    const clone = structuredClone(state === undefined ? null : state);
    n.histPush(next.href, JSON.stringify(clone), 1);
    historyState = clone;
    currentUrl = next;
    n.setUrl(next.href);
  },
  go(delta) {
    delta = Number(delta) || 0;
    if (delta === 0) n.navigate(currentUrl.href, 1);
    else n.histGo(delta);
  },
  back() {
    n.histGo(-1);
  },
  forward() {
    n.histGo(1);
  },
};

// A traversal to another entry of this document: the embedder calls this
// as a task.
function traverse(href, stateJson, x, y, restore) {
  const old = currentUrl;
  const next = new URL(href);
  currentUrl = next;
  n.setUrl(next.href);
  try {
    historyState = JSON.parse(stateJson);
  } catch {
    historyState = null;
  }
  // 2: compiled code beside the engine moved, which a page does not hear of.
  if (restore === 2) return;
  const pop = new PopStateEvent('popstate', { state: historyState });
  pop._trusted = true;
  dispatch(windowTarget, pop, true);
  if (sansHash(old) === sansHash(next) && old.hash !== next.hash) {
    dispatch(windowTarget, new HashChangeEvent('hashchange', { oldURL: old.href, newURL: next.href }), true);
  }
  if (restore === 1) n.scrollTo(x, y);
}

// Storage. Values live with the embedder: sessionStorage for the session,
// localStorage in a file when the embedder names a directory.

class Storage {
  constructor(kind) {
    Object.defineProperty(this, '_kind', { value: kind, configurable: true });
    Object.defineProperty(this, '_map', { value: new Map(), configurable: true });
    const flat = n.storeAll(kind);
    for (let i = 0; i < flat.length; i += 2) this._map.set(flat[i], flat[i + 1]);
  }
  get length() {
    return this._map.size;
  }
  key(i) {
    const k = [...this._map.keys()][i];
    return k === undefined ? null : k;
  }
  getItem(k) {
    const v = this._map.get(String(k));
    return v === undefined ? null : v;
  }
  setItem(k, v) {
    k = String(k);
    v = String(v);
    this._map.set(k, v);
    n.storeSet(this._kind, k, v);
  }
  removeItem(k) {
    k = String(k);
    if (this._map.delete(k)) n.storeSet(this._kind, k);
  }
  clear() {
    for (const k of [...this._map.keys()]) this.removeItem(k);
  }
}
const storageHandler = {
  get(target, p) {
    if (typeof p !== 'string' || p in target) {
      const v = Reflect.get(target, p, target);
      return typeof v === 'function' ? v.bind(target) : v;
    }
    const v = target._map.get(p);
    return v === undefined ? undefined : v;
  },
  set(target, p, v) {
    if (typeof p === 'string') target.setItem(p, v);
    return true;
  },
  has(target, p) {
    return p in target || (typeof p === 'string' && target._map.has(p));
  },
  deleteProperty(target, p) {
    if (typeof p === 'string') target.removeItem(p);
    return true;
  },
  ownKeys(target) {
    return [...target._map.keys()];
  },
  getOwnPropertyDescriptor(target, p) {
    if (typeof p === 'string' && target._map.has(p)) return { value: target._map.get(p), writable: true, enumerable: true, configurable: true };
    return undefined;
  },
};
const localStorage = new Proxy(new Storage(0), storageHandler);
const sessionStorage = new Proxy(new Storage(1), storageHandler);

// Media queries: the features the pages ask about, evaluated against the
// viewport the engine lays out with.

function lengthPx(text) {
  const m = /^(-?[\d.]+)(px|em|rem)?$/.exec(text.trim());
  if (!m) return NaN;
  return parseFloat(m[1]) * (m[2] === 'em' || m[2] === 'rem' ? 16 : 1);
}

function mediaFeature(text) {
  const vp = n.vp();
  const width = vp[0];
  const height = vp[1];
  text = text.trim();
  let m = /^(min-|max-)?(width|height)\s*:\s*(.+)$/.exec(text);
  if (m) {
    const have = m[2] === 'width' ? width : height;
    const want = lengthPx(m[3]);
    if (Number.isNaN(want)) return false;
    return m[1] === 'min-' ? have >= want : m[1] === 'max-' ? have <= want : have === want;
  }
  m = /^(width|height)\s*(<=|>=|<|>|=)\s*(.+)$/.exec(text);
  if (m) {
    const have = m[1] === 'width' ? width : height;
    const want = lengthPx(m[3]);
    return { '<=': have <= want, '>=': have >= want, '<': have < want, '>': have > want, '=': have === want }[m[2]];
  }
  m = /^(.+?)\s*(<=|<)\s*(width|height)(?:\s*(<=|<)\s*(.+))?$/.exec(text);
  if (m) {
    const have = m[3] === 'width' ? width : height;
    const lo = lengthPx(m[1]);
    let ok = m[2] === '<=' ? lo <= have : lo < have;
    if (m[4]) {
      const hi = lengthPx(m[5]);
      ok = ok && (m[4] === '<=' ? have <= hi : have < hi);
    }
    return ok;
  }
  m = /^([a-z-]+)\s*(?::\s*(.+))?$/.exec(text);
  if (!m) return false;
  const value = m[2] === undefined ? undefined : m[2].trim();
  switch (m[1]) {
    case 'prefers-color-scheme':
      return value === undefined || value === n.scheme();
    case 'prefers-reduced-motion': {
      const reduce = (n.preferences() & 1) !== 0;
      return value === undefined ? reduce : value === (reduce ? 'reduce' : 'no-preference');
    }
    case 'prefers-contrast': {
      const more = (n.preferences() & 2) !== 0;
      return value === undefined ? more : value === (more ? 'more' : 'no-preference');
    }
    case 'prefers-reduced-transparency':
    case 'prefers-reduced-data':
      return value === 'no-preference';
    case 'forced-colors':
    case 'inverted-colors':
      return value === 'none';
    case 'orientation':
      return value === (width >= height ? 'landscape' : 'portrait');
    case 'hover':
    case 'any-hover':
      return value === undefined || value === 'hover';
    case 'pointer':
    case 'any-pointer':
      return value === undefined || value === 'fine';
    case 'display-mode':
      return value === 'browser';
    case 'color':
    case 'color-index':
    case 'monochrome':
      return m[1] === 'color' && value === undefined;
    case 'min-resolution':
    case 'max-resolution':
    case 'resolution': {
      const r = /^([\d.]+)(dppx|x|dpi)$/.exec(value || '');
      if (!r) return false;
      const want = parseFloat(r[1]) / (r[2] === 'dpi' ? 96 : 1);
      const have = vp[4];
      return m[1] === 'min-resolution' ? have >= want : m[1] === 'max-resolution' ? have <= want : have === want;
    }
    case 'scripting':
      return value === undefined || value === 'enabled';
    case 'update':
      return value === undefined || value === 'fast';
    default:
      return false;
  }
}

// Evaluates a media condition: features joined by `and`, `or`, `not`.
function mediaCondition(text) {
  text = text.trim();
  if (text === '') return true;
  // Split at the top level.
  const parts = [];
  let depth = 0;
  let start = 0;
  const words = [];
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '(') depth++;
    else if (c === ')') depth--;
    else if (depth === 0 && /\s/.test(c)) {
      const rest = text.slice(i).match(/^\s+(and|or)\s+/);
      if (rest) {
        parts.push(text.slice(start, i));
        words.push(rest[1]);
        i += rest[0].length - 1;
        start = i + 1;
      }
    }
  }
  parts.push(text.slice(start));
  const one = (p) => {
    p = p.trim();
    if (p.startsWith('not ')) return !one(p.slice(4));
    if (p.startsWith('(') && p.endsWith(')')) {
      const inner = p.slice(1, -1);
      return /^\s*(\(|not\s)/.test(inner) || /\)\s+(and|or)\s+/.test(inner) ? mediaCondition(inner) : mediaFeature(inner);
    }
    if (p === 'all' || p === 'screen') return true;
    if (p === 'only screen' || p === 'only all') return true;
    return false;
  };
  let result = one(parts[0]);
  for (let i = 1; i < parts.length; i++) result = words[i - 1] === 'and' ? result && one(parts[i]) : result || one(parts[i]);
  return result;
}

function mediaMatches(query) {
  return query.split(',').some((q) => {
    q = q.trim().toLowerCase();
    if (q.startsWith('not ') && !q.startsWith('not (')) return !mediaCondition(q.slice(4));
    return mediaCondition(q);
  });
}

const mediaLists = new Set();
class MediaQueryList extends EventTarget {
  constructor(query) {
    super();
    this._media = String(query);
    this._last = mediaMatches(this._media);
  }
  get media() {
    return this._media;
  }
  get matches() {
    return (this._last = mediaMatches(this._media));
  }
  addEventListener(type, cb, options) {
    super.addEventListener(type, cb, options);
    mediaLists.add(this);
  }
  addListener(cb) {
    this.addEventListener('change', cb);
  }
  removeListener(cb) {
    this.removeEventListener('change', cb);
  }
}
defineHandlers(MediaQueryList.prototype, ['change']);

// The viewport or the colour scheme changed.
function environmentChanged(resized) {
  if (resized) {
    const ev = new UIEvent('resize', { view: windowTarget });
    ev._trusted = true;
    dispatch(windowTarget, ev, true);
  }
  for (const list of mediaLists) {
    const before = list._last;
    const now = mediaMatches(list._media);
    if (now !== before) {
      list._last = now;
      const ev = new MediaQueryListEvent('change', { media: list._media, matches: now });
      ev._trusted = true;
      dispatch(list, ev, true);
    }
  }
}

function viewportScrolled() {
  const ev = new Event('scroll', { bubbles: true });
  ev._trusted = true;
  dispatch(documentTarget, ev, true);
}

// Observers that need layout: checked once per frame.

// An observer lives as long as what it watches. One whose targets have all
// left the document is kept by them alone, and works again when one is back.
const kWatchers = Symbol('watchers');
const waitingObservers = new Set();
function letWait(observer, all) {
  for (const t of observer._targets.keys()) if (t.isConnected) return;
  all.delete(observer);
  for (const t of observer._targets.keys()) (t[kWatchers] ||= new Set()).add(observer);
  waitingObservers.add({ observer: new WeakRef(observer), all });
}
function wakeObservers() {
  for (const w of [...waitingObservers]) {
    const o = w.observer.deref();
    const back = o !== undefined && [...o._targets.keys()].some((t) => t.isConnected);
    if (o !== undefined && o._targets.size > 0 && !back) continue;
    waitingObservers.delete(w);
    if (!back) continue;
    for (const t of o._targets.keys()) t[kWatchers]?.delete(o);
    w.all.add(o);
  }
}

const resizeObservers = new Set();
class ResizeObserver {
  constructor(callback) {
    if (typeof callback !== 'function') throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'Function'.");
    this._callback = callback;
    this._targets = new Map();
    // The targets as the engine is asked about them, made when they change. `_ids`
    // holds the elements themselves on a compiled page.
    this._list = this._ids = null;
  }
  observe(target, options) {
    checkNode(target, 'observe');
    this._targets.set(target, { box: (options && options.box) || 'content-box', w: NaN, h: NaN });
    this._list = this._ids = null;
    resizeObservers.add(this);
    n.requestFrame();
  }
  unobserve(target) {
    this._targets.delete(target);
    this._list = this._ids = null;
    target[kWatchers]?.delete(this);
    if (this._targets.size === 0) resizeObservers.delete(this);
  }
  disconnect() {
    this._targets.clear();
    this._list = this._ids = null;
    resizeObservers.delete(this);
  }
}

function deliverResize() {
  let ran = false;
  for (const o of [...resizeObservers]) {
    if (o._list === null) {
      o._list = [...o._targets];
      o._ids = n.targets(o._list.map(([target]) => target[kId]));
      o._known = Float64Array.from(o._list.flatMap(([, s]) => [s.box === 'border-box' ? 1 : 0, s.w, s.h]));
    }
    const changed = n.resized(o._ids, o._known);
    if (changed === undefined) {
      letWait(o, resizeObservers);
      continue;
    }
    const entries = [];
    for (const i of changed) {
      const [target, state] = o._list[i];
      const b = n.boxes(target[kId]);
      const border = state.box === 'border-box';
      const [w, h] = border ? [b[2], b[3]] : [b[0], b[1]];
      if (state.w === w && state.h === h) continue;
      o._known[i * 3 + 1] = state.w = w;
      o._known[i * 3 + 2] = state.h = h;
      const size = (w, h) => [{ inlineSize: w, blockSize: h }];
      entries.push({
        target,
        contentRect: new DOMRect(b[4], b[5], b[0], b[1]),
        contentBoxSize: size(b[0], b[1]),
        borderBoxSize: size(b[2], b[3]),
        devicePixelContentBoxSize: size(b[0] * n.vp()[4], b[1] * n.vp()[4]),
      });
    }
    letWait(o, resizeObservers);
    if (entries.length === 0) continue;
    ran = true;
    try {
      o._callback(entries, o);
    } catch (e) {
      reportError(e);
    }
    n.drain();
  }
  return ran;
}

const intersectionObservers = new Set();
function parseMargin(text) {
  const parts = String(text || '0px')
    .trim()
    .split(/\s+/)
    .map((p) => ({ value: parseFloat(p) || 0, percent: p.endsWith('%') }));
  const [t, r = t, b = t, l = r] = parts;
  return [t, r, b, l];
}
class IntersectionObserver {
  constructor(callback, options) {
    if (typeof callback !== 'function') throw new TypeError("Failed to construct 'IntersectionObserver': parameter 1 is not of type 'Function'.");
    this._callback = callback;
    const o = options || {};
    this.root = o.root || null;
    this.rootMargin = o.rootMargin || '0px 0px 0px 0px';
    const th = o.threshold === undefined ? [0] : Array.isArray(o.threshold) ? o.threshold.slice() : [o.threshold];
    this.thresholds = th.sort((a, b) => a - b);
    this._margin = parseMargin(o.rootMargin);
    this._targets = new Map();
    this._list = this._ids = null;
    this._records = [];
  }
  observe(target) {
    checkNode(target, 'observe');
    if (!this._targets.has(target)) {
      this._targets.set(target, { index: -1, intersecting: null });
      this._list = this._ids = null;
    }
    intersectionObservers.add(this);
    n.requestFrame();
  }
  unobserve(target) {
    this._targets.delete(target);
    this._list = this._ids = null;
    target[kWatchers]?.delete(this);
    if (this._targets.size === 0) intersectionObservers.delete(this);
  }
  disconnect() {
    this._targets.clear();
    this._list = this._ids = null;
    intersectionObservers.delete(this);
  }
  takeRecords() {
    return this._records.splice(0);
  }
}

function deliverIntersections() {
  let ran = false;
  const vp = n.vp();
  for (const o of [...intersectionObservers]) {
    let root;
    let within;
    if (o.root !== null && o.root.nodeType === 1) {
      within = o.root[kId];
      const r = n.rect(o.root[kId]);
      root = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
    } else root = [0, 0, vp[0], vp[1]];
    const w = root[2] - root[0];
    const h = root[3] - root[1];
    const m = o._margin;
    const px = (side, extent) => (side.percent ? (side.value / 100) * extent : side.value);
    root = [root[0] - px(m[3], w), root[1] - px(m[0], h), root[2] + px(m[1], w), root[3] + px(m[2], h)];
    if (o._list === null) {
      o._list = [...o._targets];
      o._ids = n.targets(o._list.map(([target]) => target[kId]));
      // A target that was not told about yet differs from every answer.
      o._known = Int32Array.from(o._list.flatMap(([, s]) => (s.intersecting === null ? [-2, 0] : [s.index, s.intersecting ? 1 : 0])));
    }
    const changed = n.crossed(o._ids, o._known, within, root, o.thresholds);
    if (changed === undefined) {
      letWait(o, intersectionObservers);
      continue;
    }
    const entries = [];
    for (let at = 0; at < changed.length; at += 9) {
      const i = changed[at];
      const [target, state] = o._list[i];
      const r = [changed[at + 1], changed[at + 2], changed[at + 3] - changed[at + 1], changed[at + 4] - changed[at + 2]];
      // What the scroll containers around the target leave of it, NaN for nothing.
      const x0 = Math.max(changed[at + 5], root[0]);
      const y0 = Math.max(changed[at + 6], root[1]);
      const x1 = Math.min(changed[at + 7], root[2]);
      const y1 = Math.min(changed[at + 8], root[3]);
      const intersecting = x1 >= x0 && y1 >= y0;
      const area = r[2] * r[3];
      const ratio = !intersecting ? 0 : area > 0 ? ((x1 - x0) * (y1 - y0)) / area : 1;
      let index = -1;
      if (intersecting) {
        index = 0;
        for (let i = 0; i < o.thresholds.length; i++) if (ratio >= o.thresholds[i]) index = i + 1;
        if (index === 0 && ratio === 0 && o.thresholds[0] > 0) index = 0;
      }
      const isIntersecting = intersecting && (o.thresholds[0] === 0 || ratio >= o.thresholds[0]);
      if (state.intersecting === isIntersecting && state.index === index) continue;
      o._known[i * 2] = state.index = index;
      o._known[i * 2 + 1] = isIntersecting ? 1 : 0;
      state.intersecting = isIntersecting;
      entries.push({
        target,
        isIntersecting,
        intersectionRatio: ratio,
        boundingClientRect: new DOMRect(r[0], r[1], r[2], r[3]),
        intersectionRect: intersecting ? new DOMRect(x0, y0, x1 - x0, y1 - y0) : new DOMRect(),
        rootBounds: new DOMRect(root[0], root[1], root[2] - root[0], root[3] - root[1]),
        time: n.now(),
      });
    }
    letWait(o, intersectionObservers);
    if (entries.length === 0) continue;
    ran = true;
    try {
      o._callback(entries, o);
    } catch (e) {
      reportError(e);
    }
    n.drain();
  }
  return ran;
}

// Computed style: a view that asks the engine per property.
class ComputedStyle {
  constructor(el, pseudo) {
    this._el = el;
    this._pseudo = pseudo;
  }
  getPropertyValue(name) {
    if (this._pseudo) return '';
    return n.style(this._el[kId], String(name));
  }
  getPropertyPriority() {
    return '';
  }
  get length() {
    return 0;
  }
  item() {
    return '';
  }
  get cssText() {
    return '';
  }
}
const computedHandler = {
  get(target, p) {
    if (typeof p !== 'string') return undefined;
    if (p in target) {
      const v = Reflect.get(target, p, target);
      return typeof v === 'function' ? v.bind(target) : v;
    }
    return target.getPropertyValue(p === 'cssFloat' ? 'float' : camelToKebab(p));
  },
  set() {
    throw domError('NoModificationAllowedError', 'Computed styles are read-only.');
  },
};
function getComputedStyle(el, pseudo) {
  checkNode(el, 'getComputedStyle');
  return new Proxy(new ComputedStyle(el, pseudo), computedHandler);
}

const CSS = {
  escape(value) {
    const s = String(value);
    let out = '';
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c === 0) out += String.fromCharCode(0xFFFD);
      else if ((c >= 1 && c <= 31) || c === 127 || (i === 0 && c >= 48 && c <= 57) || (i === 1 && c >= 48 && c <= 57 && s.charCodeAt(0) === 45)) out += `\\${c.toString(16)} `;
      else if (i === 0 && s.length === 1 && c === 45) out += `\\${s[i]}`;
      else if (c >= 128 || c === 45 || c === 95 || (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122)) out += s[i];
      else out += `\\${s[i]}`;
    }
    return out;
  },
  supports(a, b) {
    if (b !== undefined) return n.cssSupports(String(a)) === 1 && n.cssValid(String(a), String(b)) === 1;
    const m = /^\s*\(?\s*([a-zA-Z-]+)\s*:\s*([^)]+?)\s*\)?\s*$/.exec(String(a));
    if (!m) return false;
    return n.cssSupports(m[1]) === 1 && n.cssValid(m[1], m[2]) === 1;
  },
};

// The console sink. Arguments are formatted here; the embedder gets text.

function inspect(v, depth, seen) {
  if (typeof v === 'string') return depth === 0 ? v : JSON.stringify(v);
  if (typeof v === 'function') return `[Function: ${v.name || 'anonymous'}]`;
  if (typeof v === 'symbol') return v.toString();
  if (typeof v === 'bigint') return `${v}n`;
  if (v === null || typeof v !== 'object') return String(v);
  if (v instanceof Error) {
    const head = `${v.name}: ${v.message}`;
    const stack = String(v.stack || '');
    // Some engines begin the stack with the head.
    if (stack.startsWith(head)) return stack;
    return stack ? `${head}\n${stack}` : head;
  }
  if (v[kId] !== undefined) {
    if (v.nodeType === 1) return `<${v.localName}${v.id ? `#${v.id}` : ''}>`;
    return v.nodeName;
  }
  if (seen.includes(v)) return '[Circular]';
  if (depth > 3) return Array.isArray(v) ? '[Array]' : '[Object]';
  seen.push(v);
  let out;
  try {
    if (Array.isArray(v)) out = `[${v.map((x) => inspect(x, depth + 1, seen)).join(', ')}]`;
    else if (v instanceof Map) out = `Map(${v.size}) {${[...v].map(([k, x]) => `${inspect(k, depth + 1, seen)} => ${inspect(x, depth + 1, seen)}`).join(', ')}}`;
    else if (v instanceof Set) out = `Set(${v.size}) {${[...v].map((x) => inspect(x, depth + 1, seen)).join(', ')}}`;
    else if (v instanceof Date) out = v.toISOString();
    else {
      const name = v.constructor && v.constructor.name && v.constructor.name !== 'Object' ? `${v.constructor.name} ` : '';
      out = `${name}{${Object.keys(v)
        .map((k) => `${k}: ${inspect(v[k], depth + 1, seen)}`)
        .join(', ')}}`;
    }
  } catch {
    out = '[Object]';
  }
  seen.pop();
  return out;
}

function formatArgs(args) {
  if (args.length === 0) return '';
  const out = [];
  let i = 0;
  if (typeof args[0] === 'string' && args[0].includes('%')) {
    i = 1;
    out.push(
      args[0].replace(/%([sdifoOc%])/g, (m, c) => {
        if (c === '%') return '%';
        if (i >= args.length) return m;
        const a = args[i++];
        if (c === 'c') return '';
        if (c === 's') return typeof a === 'string' ? a : inspect(a, 1, []);
        if (c === 'd' || c === 'i') return String(parseInt(a, 10));
        if (c === 'f') return String(parseFloat(a));
        return inspect(a, 1, []);
      })
    );
  }
  for (; i < args.length; i++) out.push(inspect(args[i], 0, []));
  return out.join(' ');
}

const counts = new Map();
const clocks = new Map();
const console = {
  log: (...a) => n.log(1, formatArgs(a), ''),
  info: (...a) => n.log(1, formatArgs(a), ''),
  debug: (...a) => n.log(0, formatArgs(a), ''),
  warn: (...a) => n.log(2, formatArgs(a), ''),
  error: (...a) => n.log(3, formatArgs(a), a.length > 0 && a[0] instanceof Error ? String(a[0].stack || '') : ''),
  // Only the stack is part of console.trace output.
  // oxlint-disable-next-line unicorn/error-message
  trace: (...a) => n.log(1, `Trace: ${formatArgs(a)}`, String(new Error().stack || '')),
  dir: (v) => n.log(1, inspect(v, 1, []), ''),
  dirxml: (v) => n.log(1, inspect(v, 1, []), ''),
  table: (v) => n.log(1, inspect(v, 1, []), ''),
  assert: (ok, ...a) => {
    if (!ok) n.log(3, `Assertion failed${a.length ? `: ${formatArgs(a)}` : ''}`, '');
  },
  group: (...a) => {
    if (a.length) n.log(1, formatArgs(a), '');
  },
  groupCollapsed: (...a) => {
    if (a.length) n.log(1, formatArgs(a), '');
  },
  groupEnd: () => {},
  count: (label = 'default') => {
    const c = (counts.get(label) || 0) + 1;
    counts.set(label, c);
    n.log(1, `${label}: ${c}`, '');
  },
  countReset: (label = 'default') => counts.delete(label),
  time: (label = 'default') => clocks.set(label, n.now()),
  timeEnd: (label = 'default') => {
    if (clocks.has(label)) n.log(1, `${label}: ${(n.now() - clocks.get(label)).toFixed(3)} ms`, '');
    clocks.delete(label);
  },
  timeLog: (label = 'default') => {
    if (clocks.has(label)) n.log(1, `${label}: ${(n.now() - clocks.get(label)).toFixed(3)} ms`, '');
  },
  clear: () => {},
};

// Structured clone of what the pages pass: history state and messages.
function structuredClone(value, options, seen) {
  if (value === null || typeof value !== 'object') {
    if (typeof value === 'function' || typeof value === 'symbol') throw domError('DataCloneError', `${String(value).slice(0, 60)} could not be cloned.`);
    return value;
  }
  seen = seen || new Map();
  if (seen.has(value)) return seen.get(value);
  if (value[kId] !== undefined || value instanceof EventTarget) throw domError('DataCloneError', 'The object could not be cloned.');
  let out;
  // Clone the timestamp without invoking user conversion hooks.
  // oxlint-disable-next-line unicorn/consistent-date-clone
  if (value instanceof Date) return new Date(value.getTime());
  if (value instanceof RegExp) return new RegExp(value.source, value.flags);
  if (value instanceof ArrayBuffer) return value.slice(0);
  if (ArrayBuffer.isView(value)) return new value.constructor(value);
  if (value instanceof Map) {
    out = new Map();
    seen.set(value, out);
    for (const [k, v] of value) out.set(structuredClone(k, undefined, seen), structuredClone(v, undefined, seen));
    return out;
  }
  if (value instanceof Set) {
    out = new Set();
    seen.set(value, out);
    for (const v of value) out.add(structuredClone(v, undefined, seen));
    return out;
  }
  if (value instanceof Error) {
    const C = globalThis[value.name] || Error;
    out = new (typeof C === 'function' ? C : Error)(value.message);
    out.stack = value.stack;
    return out;
  }
  if (Array.isArray(value)) {
    out = new Array(value.length);
    seen.set(value, out);
    for (let i = 0; i < value.length; i++) if (i in value) out[i] = structuredClone(value[i], undefined, seen);
    return out;
  }
  out = {};
  seen.set(value, out);
  for (const k of Object.keys(value)) out[k] = structuredClone(value[k], undefined, seen);
  return out;
}

// The navigation timing entry of the document. Times are milliseconds since
// `timeOrigin`, which is when the script engine started: the document was
// fetched and parsed before that, so those phases read as zero.
const navigationEntry = {
  name: '',
  entryType: 'navigation',
  initiatorType: 'navigation',
  type: 'navigate',
  startTime: 0,
  duration: 0,
  redirectCount: 0,
  fetchStart: 0,
  requestStart: 0,
  responseStart: 0,
  responseEnd: 0,
  domInteractive: 0,
  domContentLoadedEventStart: 0,
  domContentLoadedEventEnd: 0,
  domComplete: 0,
  loadEventStart: 0,
  loadEventEnd: 0,
  toJSON() {
    const out = {};
    for (const k of Object.keys(this)) if (typeof this[k] !== 'function') out[k] = this[k];
    return out;
  },
};

const performance = {
  timeOrigin: n.epoch(),
  now: () => n.now(),
  mark: (name) => ({ name, entryType: 'mark', startTime: n.now(), duration: 0 }),
  measure: (name) => ({ name, entryType: 'measure', startTime: 0, duration: n.now() }),
  clearMarks() {},
  clearMeasures() {},
  getEntries: () => [navigationEntry],
  getEntriesByType: (type) => (type === 'navigation' ? [navigationEntry] : []),
  getEntriesByName: (name) => (name === navigationEntry.name ? [navigationEntry] : []),
  toJSON: () => ({ timeOrigin: n.epoch() }),
};

const crypto = {
  getRandomValues(array) {
    if (!ArrayBuffer.isView(array) || array instanceof Float32Array || array instanceof Float64Array) {
      throw domError('TypeMismatchError', "Failed to execute 'getRandomValues' on 'Crypto': The provided ArrayBufferView is not an integer array type.");
    }
    if (array.byteLength > 65536) throw domError('QuotaExceededError', 'The ArrayBufferView exceeds the number of bytes of entropy available via this API (65536).');
    const bytes = n.random(array.byteLength);
    new Uint8Array(array.buffer, array.byteOffset, array.byteLength).set(bytes);
    return array;
  },
  randomUUID() {
    const b = n.random(16);
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    const h = b.map((x) => x.toString(16).padStart(2, '0'));
    return `${h.slice(0, 4).join('')}-${h.slice(4, 6).join('')}-${h.slice(6, 8).join('')}-${h.slice(8, 10).join('')}-${h.slice(10).join('')}`;
  },
};

const refused = (what) => Promise.reject(domError('NotAllowedError', `Failed to execute '${what}' on 'Clipboard': ${what.startsWith('read') ? 'Read' : 'Write'} permission denied.`));
const clipboard = {
  writeText(text) {
    if (!n.clipMayWrite()) return refused('writeText');
    n.clipWrite(String(text));
    return Promise.resolve();
  },
  readText() {
    const t = n.clipRead();
    if (t !== undefined) return Promise.resolve(t);
    return n.clipFormats() === undefined ? refused('readText') : Promise.resolve('');
  },
  async write(items) {
    if (!n.clipMayWrite()) return refused('write');
    const list = [...items];
    if (list.length !== 1) throw domError('NotAllowedError', "Failed to execute 'write' on 'Clipboard': Support for multiple ClipboardItems is not implemented.");
    const names = [];
    const data = [];
    for (const type of list[0].types) {
      if (!ClipboardItem.supports(type)) throw domError('NotAllowedError', `Failed to execute 'write' on 'Clipboard': Type ${type} not supported on write.`);
      const blob = await list[0].getType(type);
      if (blob.type !== '' && blob.type !== type) throw domError('NotAllowedError', `Failed to execute 'write' on 'Clipboard': Type ${type} does not match the blob's type ${blob.type}`);
      names.push(type);
      data.push(blob._bytes);
    }
    n.clipWriteFormats(names, data);
  },
  read() {
    const formats = n.clipFormats();
    if (formats === undefined) return refused('read');
    const order = ['text/plain', 'text/html', 'image/svg+xml', 'image/png'];
    const known = order.filter((f) => formats.includes(f)).concat(formats.filter((f) => f.startsWith('web ')));
    if (known.length === 0) return Promise.resolve([]);
    const items = {};
    for (const type of known) items[type] = new Blob([n.clipReadFormat(type) || new Uint8Array(0)], { type });
    return Promise.resolve([new ClipboardItem(items)]);
  },
};
Object.setPrototypeOf(clipboard, EventTarget.prototype);

const navigator = {
  userAgent: n.userAgent(),
  appName: 'Netscape',
  appVersion: n.userAgent().replace(/^Mozilla\//, ''),
  product: 'Gecko',
  vendor: 'Krate',
  platform: n.platform(),
  language: 'en-US',
  languages: ['en-US', 'en'],
  onLine: true,
  cookieEnabled: true,
  hardwareConcurrency: 1,
  maxTouchPoints: 0,
  webdriver: false,
  clipboard,
  sendBeacon(url, data) {
    fetch(url, { method: 'POST', body: data, keepalive: true }).catch(() => {});
    return true;
  },
};

// The faces the sheets declare. Their fonts are loaded with the page.
class FontFace {
  constructor(family, source, descriptors = {}) {
    this.family = String(family);
    this.style = descriptors.style || 'normal';
    this.weight = descriptors.weight || 'normal';
    this.stretch = descriptors.stretch || 'normal';
    this.unicodeRange = descriptors.unicodeRange || 'U+0-10FFFF';
    this.display = descriptors.display || 'auto';
    this.status = 'loaded';
    this.loaded = Promise.resolve(this);
  }
  load() {
    return this.loaded;
  }
}
const declaredFaces = () =>
  n.fontFaces().map((css) => {
    const d = {};
    for (const m of css.matchAll(/([a-z-]+)\s*:\s*((?:"(?:\\.|[^"])*"|[^;"])*)/g)) d[m[1]] = m[2].trim();
    const family = (d['font-family'] || '').replace(/^"(.*)"$/, '$1');
    return new FontFace(family, d.src, {
      style: d['font-style'],
      weight: d['font-weight'],
      stretch: d['font-stretch'],
      unicodeRange: d['unicode-range'],
      display: d['font-display'],
    });
  });
const fontFaceSet = Object.assign(Object.create(EventTarget.prototype), {
  status: 'loaded',
  check: () => true,
  load: () => Promise.resolve([]),
  forEach(callback, self) {
    for (const face of declaredFaces()) callback.call(self, face, face, this);
  },
  values() {
    return declaredFaces()[Symbol.iterator]();
  },
  keys() {
    return this.values();
  },
  entries() {
    return declaredFaces().map((face) => [face, face])[Symbol.iterator]();
  },
  [Symbol.iterator]() {
    return this.values();
  },
});
Object.defineProperty(fontFaceSet, 'size', { get: () => declaredFaces().length });
fontFaceSet.ready = Promise.resolve(fontFaceSet);

const screen = {
  get width() {
    return n.vp()[0];
  },
  get height() {
    return n.vp()[1];
  },
  get availWidth() {
    return n.vp()[0];
  },
  get availHeight() {
    return n.vp()[1];
  },
  colorDepth: 24,
  pixelDepth: 24,
  orientation: { type: 'landscape-primary', angle: 0, addEventListener() {}, removeEventListener() {} },
};
