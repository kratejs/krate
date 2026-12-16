// Helpers for compiled client modules, imported as "krate:client".
//
// Compiled components run once and render through @krate/runtime: an
// intrinsic element is `h(tag, props, ...children)`, whose function props
// are bindings. These helpers add React's element model on top:
//
// - A component element is a description (`el`): it becomes an instance
//   where it is placed, under the component that renders it, as React
//   places fibers. Context is looked up through those instances.
// - A region (`dyn`, `cond`, ...) re-renders when what it reads changes,
//   and binds the new render to the nodes it already has (the runtime's
//   adoption), so an element of the same type is kept, as React keeps it.
// - Hydration (`hydrateRoot`) adopts the server-rendered DOM the same way.

import {
  adoptValue,
  appendChild,
  createContext as krateCreateContext,
  createEffect,
  createEffectDeps,
  createRoot,
  createMemo,
  createSignal,
  disposeNode,
  h,
  insertAt,
  krateEventRoot,
  krateGetOwner,
  krateList,
  krateMountFields,
  krateRefsFlush,
  krateRefsHold,
  krateSetOwner,
  krateSetRef,
  krateBindRef,
  krateTrackNode,
  krateUnmount,
  krateWithOwner,
  removeRest,
  untrack,
  withDOM,
  withVNodes,
  krateSpread,
  krateFlushSync,
  createBoundary,
  noteFallbackShown,
  __krateActionState,
  __krateOptimistic,
  __krateBindFormAction,
  __krateFormStatusMount,
  __krateClass,
  createOwner,
  runWithOwner,
  handleError,
  unmountOwner,
  onCleanup,
} from 'krate:runtime';

// Owners and markers.

/** Runs fn with `owner` as the current component owner. */
function withOwner(owner, fn) {
  const prev = krateSetOwner(owner);
  try {
    return fn();
  } finally {
    krateSetOwner(prev);
  }
}

/** Wraps fn so it runs under the component owner current now. */
export function capture(fn) {
  const owner = krateGetOwner();
  return function (...args) {
    return withOwner(owner, () => fn.apply(this, args));
  };
}

const MARK = Symbol.for('krate.client.marker');

function markers() {
  const s = document.createComment('');
  const e = document.createComment('');
  s[MARK] = e[MARK] = 1;
  return [s, e];
}

// Markers of a region that an enclosing re-render left behind.
function dropStale(c) {
  while (c.next && c.next.nodeType === 8 && c.next[MARK]) {
    const n = c.next;
    c.next = n.nextSibling;
    disposeNode(n);
    n.parentNode.removeChild(n);
  }
}

function fragment(nodes) {
  const f = document.createDocumentFragment();
  for (const n of nodes) f.appendChild(n);
  return f;
}

/**
 * An adoptable value with its own markers: `fill(cursor, first)` renders
 * between them. On adoption the first fill binds server nodes at the
 * cursor; on mount it builds DOM.
 */
function ranged(fill) {
  return {
    __ka: 1,
    mount() {
      const [s, e] = markers();
      const f = fragment([s, e]);
      fill(s, e, null);
      return f;
    },
    adopt(c) {
      dropStale(c);
      const [s, e] = markers();
      insertAt(c, s);
      const inner = { parent: c.parent, next: s.nextSibling };
      inner.next = c.next;
      fill(s, e, inner);
      insertAt(inner, e);
      c.next = e.nextSibling;
    },
  };
}

/**
 * Binds `value` to the nodes between s and e, rebuilding what does not
 * match and removing what is left. Adoption skips comments, so a
 * temporary element stops it at e.
 */
function bindRange(s, e, value) {
  const stop = document.createElement('krate-end');
  e.parentNode.insertBefore(stop, e);
  const c = { parent: e.parentNode, next: s.nextSibling };
  try {
    adoptValue(value, c);
    removeRest(c, stop);
  } finally {
    stop.parentNode.removeChild(stop);
  }
}

// Inputs built on the client get their value through the DOM property,
// as React sets it (the caret then sits at the end).
function mountFields(s, e) {
  for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) {
    if (n.nodeType === 1) {
      if (n.localName === 'input') krateMountFields(n.parentNode);
      else krateMountFields(n);
    }
  }
}

// Regions.

/**
 * A region: `read` runs tracked, `build(value)` untracked; the result is
 * bound to the region's nodes, keeping nodes of the same type.
 */
function region(read, build) {
  const owner = krateGetOwner();
  return ranged((s, e, cursor) => {
    let first = true;
    let prev;
    // A read that suspends re-runs once its promise settles.
    const [retry, setRetry] = createSignal(0);
    const dispose = createEffect(() => {
      retry();
      let v;
      try {
        v = withOwner(owner, () => withVNodes(read));
      } catch (err) {
        if (isSuspend(err)) {
          const b = boundaryOf(owner);
          if (b) b.suspend(err.thenable);
          const again = () => setRetry((n) => n + 1);
          err.thenable.then(again, again);
          return;
        }
        if (routeError && routeError(err, owner, null)) return;
        throw err;
      }
      // The same value (a memoized children prop) renders the same nodes.
      if (!first && v === prev) return;
      prev = v;
      untrack(() =>
        withOwner(owner, () => {
          if (!first) {
            for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) disposeNode(n);
          }
          const tree = withVNodes(() => build(v));
          if (first && cursor) adoptValue(tree, cursor);
          else {
            bindRange(s, e, tree);
            mountFields(s, e);
            if (s.isConnected) flushRefs();
          }
        }),
      );
      first = false;
    });
    krateTrackNode(s, dispose);
  });
}

/** A region that renders what fn returns. */
export function dyn(fn) {
  return region(fn, (v) => v);
}

// A region that re-renders only when the branch `pick` selects changes.
function select(pick, build) {
  const owner = krateGetOwner();
  const sel = withOwner(owner, () => createMemo(pick));
  return region(sel, build);
}

/** `test ? a : b` */
export function cond(test, a, b) {
  return select(() => !!test(), (s) => (s ? a() : b ? b() : null));
}

/** `test && a`: a falsy test renders its own value. */
export function and(test, a) {
  return select(
    () => {
      const v = test();
      return v ? true : v;
    },
    (s) => (s === true ? a() : s),
  );
}

/** `test || b`: a truthy test renders its own value. */
export function or(test, b) {
  return select(
    () => {
      const v = test();
      return v ? v : false;
    },
    (s) => (s === false ? b() : s),
  );
}

const NULLISH = {};

/** `test ?? b` */
export function nullish(test, b) {
  return select(
    () => {
      const v = test();
      return v == null ? NULLISH : v;
    },
    (s) => (s === NULLISH ? b() : s),
  );
}

/** Content with a key: a new key mounts a fresh instance. */
export function keyed(key, build) {
  return select(key, () => build());
}

/** A `.map()` list; mode 1 passes the item and index as getters. */
export function list(items, key, render, mode) {
  const owner = krateGetOwner();
  let last = [];
  const [retry, setRetry] = createSignal(0);
  const read = () => {
    retry();
    try {
      return (last = items());
    } catch (err) {
      if (!isSuspend(err)) throw err;
      // The items wait for a promise: the boundary shows its fallback and
      // the rows stay until the read succeeds.
      const b = boundaryOf(owner);
      if (b) b.suspend(err.thenable);
      const again = () => setRetry((n) => n + 1);
      err.thenable.then(again, again);
      return last;
    }
  };
  return krateList(read, key, capture(render), mode);
}

/**
 * The value a component renders when it is not a single element: its
 * instance is unmounted with these nodes.
 */
export function root(value) {
  const owner = krateGetOwner();
  return ranged((s, e, cursor) => {
    krateTrackNode(s, () => krateUnmount(owner));
    withOwner(owner, () => {
      if (cursor) adoptValue(value, cursor);
      else bindRange(s, e, value);
    });
  });
}

// Elements.

const ELEMENT = Symbol.for('krate.client.element');

/** A component element: an instance of `type` where it is placed. */
export function el(type, props) {
  const node = {
    __ka: 1,
    [ELEMENT]: 1,
    type,
    props: props || {},
    mount() {
      const f = document.createDocumentFragment();
      appendChild(f, instantiate(node, false));
      return f;
    },
    adopt(c) {
      adoptValue(instantiate(node, true), c);
    },
  };
  return node;
}

// Renders an element's instance. One that suspends (it read a pending
// promise) is a placeholder that renders it again once the promise settles,
// and holds the nearest Suspense boundary meanwhile.
function instantiate(node, virtual) {
  const owner = krateGetOwner();
  const attempt = (v) => (v ? withVNodes(() => h(node.type, node.props)) : withDOM(() => h(node.type, node.props)));
  try {
    return attempt(virtual);
  } catch (err) {
    if (isSuspend(err)) return placeholder(err.thenable, () => withOwner(owner, () => attempt(false)), owner);
    if (routeError && routeError(err, owner, node.type)) return document.createComment('');
    throw err;
  }
}

// Set once a page renders a class component: routes errors to the nearest
// error boundary.
let routeError = null;

function isSuspend(err) {
  return !!err && typeof err === 'object' && !!err.thenable && typeof err.thenable.then === 'function';
}

function placeholder(thenable, retry, owner) {
  const marker = document.createComment('');
  const boundary = boundaryOf(owner);
  const settle = () => {
    let next;
    try {
      next = retry();
    } catch (err) {
      if (isSuspend(err)) {
        err.thenable.then(settle, settle);
        if (boundary) boundary.suspend(err.thenable);
        return;
      }
      throw err;
    }
    const f = document.createDocumentFragment();
    withDOM(() => appendChild(f, next));
    if (marker.parentNode) marker.parentNode.replaceChild(f, marker);
  };
  thenable.then(settle, settle);
  if (boundary) boundary.suspend(thenable);
  return marker;
}

/** React's isValidElement. */
export function isValidElement(v) {
  return !!v && typeof v === 'object' && (v[ELEMENT] === 1 || v.__kv === 1);
}

/** React's cloneElement on component elements and virtual nodes. */
export function cloneElement(element, props, ...children) {
  if (!element || typeof element !== 'object') return element;
  const extra = children.length ? { children: children.length === 1 ? children[0] : children } : null;
  if (element[ELEMENT] === 1) return el(element.type, spread(element.props, props, extra));
  if (element.__kv === 1) {
    return { ...element, props: spread(element.props, props), children: children.length ? children : element.children };
  }
  return element;
}

function flatten(children, out) {
  if (children == null || typeof children === 'boolean') return out;
  if (Array.isArray(children)) {
    for (const c of children) flatten(c, out);
    return out;
  }
  out.push(children);
  return out;
}

/** React's Children helpers. */
export const Children = {
  map(children, fn) {
    return children == null ? children : flatten(children, []).map((c, i) => fn(c, i));
  },
  forEach(children, fn) {
    flatten(children, []).forEach((c, i) => fn(c, i));
  },
  count(children) {
    return flatten(children, []).length;
  },
  toArray(children) {
    return flatten(children, []);
  },
  only(children) {
    const list = flatten(children, []);
    if (list.length !== 1) throw new Error('React.Children.only expected to receive a single React element child.');
    return list[0];
  },
};

// Props.

/** Merges props objects, keeping getters live (JSX spread props). */
export function spread(...parts) {
  const out = {};
  for (const p of parts) {
    if (p == null || typeof p !== 'object') continue;
    for (const k of Object.keys(p)) {
      const d = Object.getOwnPropertyDescriptor(p, k);
      if (d && d.get) Object.defineProperty(out, k, { enumerable: true, configurable: true, get: d.get.bind(p) });
      else Object.defineProperty(out, k, { enumerable: true, configurable: true, writable: true, value: p[k] });
    }
  }
  return out;
}

/** A spread object that can change: its keys read the latest object. */
export function liveProps(get) {
  const first = untrack(get) || {};
  const out = {};
  for (const k of Object.keys(first)) {
    Object.defineProperty(out, k, { enumerable: true, configurable: true, get: () => (get() || {})[k] });
  }
  return out;
}

const onceCache = new WeakMap();

/** A prop computed on its first read (markup props and children). */
export function once(obj, key, fn) {
  let m = onceCache.get(obj);
  if (!m) onceCache.set(obj, (m = new Map()));
  if (!m.has(key)) m.set(key, fn());
  return m.get(key);
}

/** The props of `src` except `omit`, read live (`{ a, ...rest }`). */
export function rest(src, omit) {
  const out = {};
  if (src == null) return out;
  for (const k of Object.keys(src)) {
    if (omit.indexOf(k) !== -1) continue;
    Object.defineProperty(out, k, { enumerable: true, configurable: true, get: () => src[k] });
  }
  return out;
}

/** A prop with a default: `({ a = 1 })`. */
export function dflt(v, d) {
  return v === undefined ? d() : v;
}

/** useState's initial value: a function is called. */
export function init(v) {
  return typeof v === 'function' ? v() : v;
}

// Refs.

// Runs fn in its own root: effects a ref callback creates outlive the
// callback (the runtime calls refs inside a throwaway tracking scope).
function rooted(fn) {
  return createRoot((dispose) => {
    fn();
    return dispose;
  });
}

// Refs of elements built on the client attach once the element is in the
// document with its children, as React attaches them in the commit.
const pendingRefs = [];
let refsQueued = false;

function flushRefs() {
  refsQueued = false;
  // A ref of content that is not in the document yet (a Suspense boundary
  // still showing its fallback) waits for a later flush.
  const waiting = [];
  for (const p of pendingRefs.splice(0)) {
    if (p.dead) continue;
    if (p.el.isConnected) p.undo = krateSetRef(p.r, p.el);
    else waiting.push(p);
  }
  pendingRefs.push(...waiting);
}

/** An element's ref. */
export function ref(r) {
  if (!r) return r;
  return (el) => {
    if (!el) return undefined;
    if (el.isConnected) return krateSetRef(r, el);
    const p = { r, el, dead: false, undo: null };
    pendingRefs.push(p);
    if (!refsQueued) {
      refsQueued = true;
      queueMicrotask(flushRefs);
    }
    return () => {
      p.dead = true;
      if (p.undo) p.undo();
    };
  };
}

/** Several refs on one element. */
export function refs(...list) {
  return (el) => {
    const undo = list.map((r) => (r ? krateSetRef(r, el) : null));
    return () => {
      for (const u of undo) if (u) u();
    };
  };
}

/**
 * A ref that can change (an inline callback is a new ref on every render):
 * the old one is detached and the new one attached when it changes.
 */
export function bindRef(get) {
  return (el) => {
    if (!el) return undefined;
    let undo = null;
    const attach = (r) => {
      undo = r ? krateSetRef(r, el) : null;
    };
    attach(untrack(get));
    const stop = createRoot((dispose) => {
      let first = true;
      createEffect(() => {
        const r = get();
        if (first) {
          first = false;
          return;
        }
        untrack(() => {
          if (undo) undo();
          attach(r);
        });
      });
      return dispose;
    });
    return () => {
      stop();
      if (undo) undo();
    };
  };
}

/** A spread that can change, applied to the element. */
export function spreadRef(get) {
  return (el) => (el ? rooted(() => krateSpread(el, get)) : undefined);
}

/** `dangerouslySetInnerHTML` that can change. */
export function innerHTML(get) {
  return (el) =>
    el
      ? rooted(() =>
          createEffect(() => {
            const v = get();
            const html = v && v.__html != null ? String(v.__html) : '';
            if (el.innerHTML !== html) el.innerHTML = html;
          }),
        )
      : undefined;
}

/** `autoFocus`: React focuses the element when it mounts. */
export function autoFocus(get) {
  return (node) => {
    if (node && typeof node.focus === 'function' && untrack(get)) {
      queueMicrotask(() => node.isConnected && node.focus());
    }
  };
}

/** A select's value is applied once its options are in place. */
export function selectValue(get) {
  return (el) => {
    if (!el) return;
    queueMicrotask(() => {
      const v = untrack(get);
      if (v == null) return;
      const want = Array.isArray(v) ? v.map(String) : [String(v)];
      for (const o of el.options) o.selected = want.indexOf(o.value) !== -1;
    });
  };
}

/** useImperativeHandle */
export function imperativeHandle(ref, create, deps) {
  createEffectDeps(() => (ref ? krateSetRef(ref, create()) : undefined), deps, 'layout');
}

// Context, through the instance tree.

const providers = new WeakMap();

/** createContext */
export function context(defaultValue) {
  const ctx = krateCreateContext(defaultValue);
  ctx.Provider = (props) => provide(ctx, () => props.value, () => props.children);
  return ctx;
}

/** Renders `build()` with `ctx` provided as `get()`. */
export function provide(ctx, get, build) {
  const owner = krateGetOwner();
  let inner = null;
  return ranged((s, e, cursor) => {
    const { value } = withOwner(owner, () =>
      krateWithOwner(() => {
        inner = krateGetOwner();
        providers.set(inner, { ctx, get });
        return withVNodes(build);
      }),
    );
    krateTrackNode(s, () => krateUnmount(inner));
    withOwner(inner, () => {
      if (cursor) adoptValue(value, cursor);
      else bindRange(s, e, value);
    });
  });
}

function lookup(ctx) {
  for (let o = krateGetOwner(); o; o = o.parent) {
    const p = providers.get(o);
    if (p && p.ctx === ctx) return p.get;
  }
  return null;
}

/** useContext: a getter of the nearest provided value. */
export function useContext(ctx) {
  if (!ctx) return () => undefined;
  const get = lookup(ctx);
  return get || (() => ctx.defaultValue);
}

/** `<Ctx.Consumer>{(value) => ...}</Ctx.Consumer>` */
export function consumer(ctx, render) {
  const get = useContext(ctx);
  return dyn(() => (typeof render === 'function' ? render(get()) : null));
}

// Ids, in React's client format.

let ids = 0;

/** useId */
export function useId() {
  return '_r_' + (ids++).toString(32) + '_';
}

// Portals.

/** createPortal: the content mounts into the container. */
export function portal(build, target) {
  const b = capture(build);
  const mount = () => {
    const anchor = document.createComment('');
    anchor[MARK] = 1;
    const container = target();
    const f = document.createDocumentFragment();
    withDOM(() => appendChild(f, b()));
    const nodes = Array.from(f.childNodes);
    for (const n of nodes) n.__kpp = anchor;
    if (container && container.nodeType) {
      const rootEl = document.getElementById('root');
      if (container.nodeType === 1 && !(rootEl && rootEl.contains(container))) krateEventRoot(container);
      container.appendChild(f);
    }
    krateTrackNode(anchor, () => {
      for (const n of nodes) {
        disposeNode(n);
        if (n.parentNode) n.parentNode.removeChild(n);
      }
    });
    return anchor;
  };
  return {
    __ka: 1,
    mount,
    adopt(c) {
      dropStale(c);
      insertAt(c, mount());
    },
  };
}

/**
 * `<title>`, `<meta>` and `<link>` rendered in a component: React 19
 * hoists them into the document head.
 */
export function hoist(build) {
  const owner = krateGetOwner();
  const mount = () => {
    const anchor = document.createComment('');
    anchor[MARK] = 1;
    const f = document.createDocumentFragment();
    withOwner(owner, () => withDOM(() => appendChild(f, build())));
    const nodes = Array.from(f.childNodes);
    // The document title is the first <title>: a hoisted one goes first.
    const title = nodes.some((n) => n.localName === 'title') ? document.head.querySelector('title') : null;
    document.head.insertBefore(f, title);
    krateTrackNode(anchor, () => {
      for (const n of nodes) {
        disposeNode(n);
        if (n.parentNode) n.parentNode.removeChild(n);
      }
    });
    return anchor;
  };
  return {
    __ka: 1,
    mount,
    adopt(c) {
      dropStale(c);
      // The server wrote the tag in place: it moves to the head.
      const n = c.next;
      if (n && n.nodeType === 1 && /^(title|meta|link)$/.test(n.localName)) {
        c.next = n.nextSibling;
        n.parentNode.removeChild(n);
      }
      insertAt(c, mount());
    },
  };
}

/** flushSync */
export function flushSync(fn) {
  const v = fn ? fn() : undefined;
  krateFlushSync();
  return v;
}

// Suspense.

const suspenseBoundaries = new WeakMap();

function boundaryOf(owner) {
  for (let o = owner; o; o = o.parent) {
    const b = suspenseBoundaries.get(o);
    if (b) return b;
  }
  return null;
}

/** Thrown by a read of a pending promise. */
class Suspend {
  constructor(thenable) {
    this.thenable = thenable;
  }
}

function track(t) {
  if (t.status) return t;
  t.status = 'pending';
  t.then(
    (v) => {
      t.status = 'fulfilled';
      t.value = v;
    },
    (e) => {
      t.status = 'rejected';
      t.reason = e;
    },
  );
  return t;
}

/** React's use(): a context value, or a promise's value (suspending). */
export function use(value) {
  if (value && typeof value.useContextLive === 'function') return useContext(value)();
  if (value && typeof value.then === 'function') {
    const t = track(value);
    if (t.status === 'fulfilled') return t.value;
    if (t.status === 'rejected') throw t.reason;
    throw new Suspend(t);
  }
  return value;
}

/** React.lazy */
export function lazy(loader) {
  let payload = null;
  return function Lazy(props) {
    if (!payload) payload = track(loader());
    if (payload.status === 'rejected') throw payload.reason;
    if (payload.status !== 'fulfilled') throw new Suspend(payload);
    const mod = payload.value;
    const impl = mod && typeof mod === 'object' && 'default' in mod ? mod.default : mod;
    return root(el(impl, props));
  };
}

/**
 * `<Suspense fallback>`: the content renders out of the document; while
 * anything in it waits for a promise, the fallback shows instead.
 */
export function suspense(fallback, content) {
  const owner = krateGetOwner();
  return {
    __ka: 1,
    mount() {
      const [s, e] = markers();
      const f = fragment([s, e]);
      start(s, e);
      return f;
    },
    adopt(c) {
      dropStale(c);
      // The server rendered the content between `k:` markers: it is
      // rendered again here.
      const first = c.next;
      if (first && first.nodeType === 8 && (first.nodeValue || '').indexOf('k:') === 0) {
        const close = '/' + first.nodeValue;
        let n = first;
        while (n && !(n.nodeType === 8 && n.nodeValue === close)) n = n.nextSibling;
        if (n) {
          const after = n.nextSibling;
          removeRest({ parent: c.parent, next: first }, after);
          c.next = after;
        }
      }
      const [s, e] = markers();
      insertAt(c, s);
      insertAt(c, e);
      start(s, e);
    },
  };
  function start(s, e) {
    const { owner: inner } = withOwner(owner, () => krateWithOwner(() => {}));
    krateTrackNode(s, () => krateUnmount(inner));
    // Suspensions while the content is first built are collected, then
    // handed to the boundary once it knows which side shows first.
    const early = [];
    suspenseBoundaries.set(inner, { suspend: (t) => early.push(t) });
    const body = document.createDocumentFragment();
    withOwner(inner, () => withDOM(() => appendChild(body, content())));
    const fb = document.createDocumentFragment();
    withOwner(owner, () => withDOM(() => appendChild(fb, fallback())));
    let stash;
    if (early.length) {
      e.parentNode.insertBefore(fb, e);
      stash = body;
      noteFallbackShown();
    } else {
      e.parentNode.insertBefore(body, e);
      stash = fb;
    }
    // The first reveal moves the content in; later suspensions hide it in
    // place (React keeps revealed content mounted, hidden).
    let revealed = !early.length;
    let shown = null;
    const hide = (on) => {
      for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) {
        if (n.nodeType === 1) {
          if (on) n.style.setProperty('display', 'none', 'important');
          else if (n.style) n.style.removeProperty('display');
        }
      }
    };
    const swap = (show) => {
      const parent = s.parentNode;
      if (!parent) return;
      if (!revealed) {
        if (!show) return;
        revealed = true;
        for (let n = s.nextSibling; n && n !== e; ) {
          const next = n.nextSibling;
          disposeNode(n);
          parent.removeChild(n);
          n = next;
        }
        parent.insertBefore(stash, e);
        stash = null;
        flushRefs();
        return;
      }
      if (!show) {
        hide(true);
        shown = document.createDocumentFragment();
        withOwner(owner, () => withDOM(() => appendChild(shown, fallback())));
        const nodes = Array.from(shown.childNodes);
        parent.insertBefore(shown, e);
        shown = nodes;
      } else {
        for (const n of shown || []) {
          disposeNode(n);
          if (n.parentNode) n.parentNode.removeChild(n);
        }
        shown = null;
        hide(false);
      }
    };
    const boundary = createBoundary('client', swap, { anchor: s, initialContent: early.length === 0 });
    suspenseBoundaries.set(inner, boundary);
    for (const t of early) boundary.suspend(t);
  }
}

// Class components.

const classOwners = new WeakMap();

function boundaryOwnerOf(owner) {
  for (let o = owner; o; o = o.parent) {
    const b = classOwners.get(o);
    if (b) return b;
  }
  return null;
}

function nameOf(type) {
  return (type && (type.displayName || type.name)) || 'Component';
}

/**
 * The instance behind a lowered class component: the runtime's class
 * controller, in an owner of the error-boundary tree that follows the
 * component instances.
 */
export function classInstance(props, getState, setState, spec) {
  if (!routeError) {
    routeError = (err, owner, type) => {
      const b = boundaryOwnerOf(owner);
      if (!b) return false;
      handleError(err, createOwner(nameOf(type), b));
      return true;
    };
  }
  const component = krateGetOwner();
  if (spec.getDerivedStateFromProps) {
    // React derives state from the props before the first render too.
    const p = {};
    for (const k of Object.keys(props)) if (k !== 'ref' && k !== 'key') p[k] = props[k];
    const defaults = spec.defaultProps || {};
    for (const k of Object.keys(defaults)) if (p[k] === undefined) p[k] = defaults[k];
    const cur = untrack(getState);
    const d = spec.getDerivedStateFromProps(p, cur);
    if (d != null) setState({ ...cur, ...d });
  }
  const owner = createOwner(spec.name || 'Component', boundaryOwnerOf(component));
  classOwners.set(component, owner);
  const inst = runWithOwner(owner, () => __krateClass(props, getState, setState, spec));
  onCleanup(() => unmountOwner(owner));
  return inst;
}

/** Wraps an effect so what it throws reaches the nearest error boundary. */
export function guard(fn) {
  const owner = krateGetOwner();
  const route = (err) => {
    if (routeError && routeError(err, owner, null)) return;
    throw err;
  };
  // React stops an effect that keeps updating its own dependencies after 50
  // nested updates and reports it to the nearest error boundary.
  let runs = 0;
  let reset = false;
  return () => {
    if (++runs > 50) {
      runs = 0;
      route(new Error('Maximum update depth exceeded. This can happen when a component calls setState inside useEffect or useLayoutEffect, and the dependencies change on every render.'));
      return undefined;
    }
    if (!reset) {
      reset = true;
      setTimeout(() => {
        runs = 0;
        reset = false;
      }, 0);
    }
    let ret;
    try {
      ret = fn();
    } catch (err) {
      route(err);
      return undefined;
    }
    if (typeof ret !== 'function') return ret;
    return () => {
      try {
        ret();
      } catch (err) {
        route(err);
      }
    };
  };
}

// Actions.

/** A function form action (`<form action={fn}>`, `formAction={fn}`). */
export function formAction(get) {
  return (node) => {
    if (node) __krateBindFormAction(node, get);
  };
}

/** useActionState */
export function actionState(action, initial) {
  const [state, setState] = createSignal(initial);
  const [pending, setPending] = createSignal(false);
  const dispatch = __krateActionState(action, state, (v) => setState(() => v), setPending);
  return [state, dispatch, pending];
}

/** useOptimistic */
export function optimistic(base, update) {
  const [value, setValue] = createSignal(untrack(base));
  return [value, __krateOptimistic(base, (v) => setValue(() => v), update)];
}

const IDLE = Object.freeze({ pending: false, data: null, method: null, action: null });

/** useFormStatus: the status of the form the component's element is in. */
export function formStatus() {
  const [status, setStatus] = createSignal(IDLE);
  // Attached (through `ref`) once the element is in its form.
  status.ref = (node) => (node ? __krateFormStatusMount(node, { status: setStatus }) : undefined);
  return status;
}

/** Binds a form status to the element a component renders. */
export function withStatus(value, status) {
  if (value && value.__kv === 1) {
    const prev = value.props && value.props.ref;
    value.props = spread(value.props, { ref: ref(prev ? refs(prev, status.ref) : status.ref) });
  } else if (value && value.nodeType === 1) {
    ref(status.ref)(value);
  }
  return value;
}

// Attributes.

/** An attribute set through the DOM (an option's value). */
export function attr(name, get) {
  return (node) =>
    node
      ? rooted(() =>
          createEffect(() => {
            const v = get();
            if (v == null || v === false) node.removeAttribute(name);
            else node.setAttribute(name, v === true ? '' : String(v));
          }),
        )
      : undefined;
}

/** createRef */
export function createRef() {
  return { current: null };
}

/**
 * Hydrates `container` with Component: the tree is rendered as virtual
 * nodes and bound to the server-rendered DOM (mismatches are rebuilt).
 */
export function hydrateRoot(Component, props, container) {
  const node = typeof container === 'string' ? document.getElementById(container) : container;
  if (!node) return;
  krateRefsHold();
  const tree = withVNodes(() => el(Component, props || {}));
  const c = { parent: node, next: node.firstChild };
  adoptValue(tree, c);
  removeRest(c, null);
  krateRefsFlush();
  flushRefs();
  krateMountFields(node);
}

export { createSignal };
