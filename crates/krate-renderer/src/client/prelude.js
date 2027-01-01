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
  adoptRange,
  adoptValue,
  appendChild,
  createContext as krateCreateContext,
  createEffect,
  krateBranchEffect,
  createEffectDeps,
  createMemoDeps,
  createSignal,
  disposeNode,
  h,
  insertAt,
  krateAttachRef,
  krateContextGetter,
  krateDerived,
  krateEventRoot,
  krateGetOwner,
  krateHosted,
  krateList,
  krateLookup,
  krateMountFields,
  krateOwn,
  krateProvide,
  krateProvideContext,
  krateRefsBatch,
  krateRefsCommit,
  krateSetOwner,
  krateSetOwnerShown,
  krateSetRef,
  krateTrackNode,
  krateUnmount,
  krateWithOwner,
  removeRest,
  untrack,
  withDOM,
  withVNodes,
  krateSpread,
  krateSanitizeAttr,
  krateFlushSync,
  createBoundary,
  noteFallbackShown,
  __krateActionState,
  __krateOptimistic,
  __krateBindFormAction,
  __krateFormStatusMount,
  __krateClass,
  attachOwner,
  componentOwner,
  createOwner,
  krateHandleError,
  runWithOwner,
  unmountOwner,
  onCleanup,
} from 'krate:runtime';

// Renderer scenes. A renderer boundary component (`@renderer`, such as a
// three.js Canvas) evaluates its children itself, with its own `h` on
// globalThis while it does: elements become its descriptors, a function
// child is a region it re-evaluates, a `.map()` is a krateList. The helpers
// below return those forms while a scene is being evaluated, so a component
// compiled for the DOM renders in a scene too.
// The page's runtime puts its own `h` on globalThis marked `__kdom` (see
// the bundler's global runtime); any other function there is a renderer's.

/** Whether a renderer's `h` is installed (a scene is being evaluated). */
function inScene() {
  const g = globalThis.h;
  return typeof g === 'function' && g !== h && g.__kdom !== 1;
}

/** `h()` of the scene being evaluated, else the DOM's. */
export function sceneH(...args) {
  return inScene() ? globalThis.h(...args) : h(...args);
}

// A component element in a scene. A string type (react-konva's `Rect`
// constant) is an element: its children are `h()` arguments, as a renderer
// mounts them; getter props stay getters.
function sceneElement(type, props) {
  if (typeof type !== 'string') return globalThis.h(type, props);
  const own = {};
  for (const k of Object.keys(props)) {
    if (k !== 'children') Object.defineProperty(own, k, Object.getOwnPropertyDescriptor(props, k));
  }
  const c = props.children;
  return c === undefined ? globalThis.h(type, own) : globalThis.h(type, own, ...(Array.isArray(c) ? c : [c]));
}

const PROVIDED = Symbol('krate.client.provided');

/**
 * The children of a renderer component: `build` returns the scene
 * description. The providers around the call site are listed on it
 * (`__kctx`), so the components the renderer runs later read them.
 */
export function sceneChildren(build) {
  const entries = krateLookup(PROVIDED);
  const children = () => build();
  if (entries && entries.length) children.__kctx = entries.slice();
  return children;
}

// Module initializers run outside the hydration root.
export function moduleElement(...args) {
  return withVNodes(() => h(...args));
}

// Preserve edits made before the first controlled binding runs. Subsequent
// events and reactive updates use the runtime's normal control semantics.
export function field(...args) {
  const v = h(...args);
  if (v.__kv !== 1) return v;
  return {
    __ka: 1,
    mount: () => withDOM(() => h(...args)),
    adopt(c) {
      let el = c.next;
      while (el && el !== c.end && el.nodeType === 8) el = el.nextSibling;
      if (!el || el === c.end || el.localName !== v.tag) return adoptValue(v, c);
      const restore = fieldEdit(el);
      adoptValue(v, c);
      if (restore) restore();
    },
  };
}

function fieldEdit(el) {
  if (el.localName === 'select') {
    const options = Array.from(el.options);
    const selected = options.map(o => o.selected);
    const initial = options.findLastIndex(o => o.defaultSelected);
    const dirty = el.multiple
      ? options.some((o, i) => o.defaultSelected !== selected[i])
      : el.selectedIndex !== (initial === -1 ? options.findIndex(o => !o.disabled) : initial);
    if (dirty) return () => options.forEach((o, i) => { o.selected = selected[i]; });
  } else if ((el.localName === 'input' || el.localName === 'textarea') && el.type !== 'file') {
    const check = el.type === 'checkbox' || el.type === 'radio';
    const key = check ? 'checked' : 'value';
    const before = el[key];
    if (before !== (check ? el.defaultChecked : el.defaultValue)) {
      return () => { if (el[key] !== before) el[key] = before; };
    }
  }
}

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
  while (c.next && c.next !== c.end && c.next.nodeType !== 1 && c.next[MARK]) {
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

function safeInsertAt(c, node) {
  if (c.next && c.next.parentNode !== c.parent) c.next = null;
  insertAt(c, node);
}

// A value that ties a component's unmount to its nodes (see krateOwn):
// anything but an element or an adoptable is a region that never changes. It
// belongs to the component it is placed under (a provider), hence MARK.
function owned(value) {
  if (value && typeof value === 'object' && (value.__kv === 1 || value.__ka === 1 || value.nodeType === 1)) return value;
  return region(() => value, (v) => v, MARK);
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
 * bound to the region's nodes, keeping nodes of the same type. Most regions
 * only ever show a text: one is that text node, with no markers. Once it
 * renders something else, the emptied text is its first marker.
 */
function region(read, build, at = krateGetOwner()) {
  // Renders at the cursor. Returns the first node and the end marker, if it
  // has one.
  const bind = (c, fresh) => {
    const owner = at === MARK ? krateGetOwner() : at;
    dropStale(c);
    let cursor = { parent: c.parent, next: c.next, end: c.end };
    let s;
    let e;
    let first = true;
    let prev;
    // A read that suspends re-runs once its promise settles.
    let retry;
    const place = () => {
      if (s) {
        s.data = '';
        s.parentNode.insertBefore((e = document.createComment('')), s.nextSibling);
        s[MARK] = e[MARK] = 1;
      } else {
        [s, e] = markers();
        safeInsertAt(cursor, s);
      }
    };
    const dispose = krateRefsBatch(() => krateBranchEffect(() => {
      if (retry) retry[0]();
      let v;
      try {
        v = withOwner(owner, () => withVNodes(read));
      } catch (err) {
        if (isSuspend(err)) {
          if (!retry) (retry = createSignal(0))[0]();
          waitFor(err.thenable, owner, retry[1]);
          return;
        }
        if (routeError && routeError(err, owner, owner && owner.__kname ? { displayName: owner.__kname } : null)) return;
        throw err;
      }
      // The same value (a memoized children prop) renders the same nodes.
      if (!first && v === prev) return;
      prev = v;
      untrack(() =>
        withOwner(owner, () => {
          if (!first && e) {
            for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) disposeNode(n);
          }
          krateRefsBatch(() => {
            const tree = withVNodes(() => build(v));
            if (!e && /^(str|num|big)/.test(typeof tree)) {
              const text = String(tree);
              if (!s) {
                adoptValue(text, cursor);
                s = cursor.next ? cursor.next.previousSibling : cursor.parent.lastChild;
              } else if (s.data !== text) s.data = text;
              return;
            }
            if (!e) place();
            if (first && cursor) adoptValue(tree, cursor);
            else {
              adoptRange(tree, s, e);
              mountFields(s, e);
            }
          });
        }),
      );
      first = false;
    }));
    // The first read waits, or failed and was handled.
    if (!s) place();
    krateTrackNode(s, dispose);
    if (e && !e.parentNode) {
      // The retry threw again. Keep the fallback inside the updating region.
      if (c.retryOwner?.inError) cursor.next = c.end;
      safeInsertAt(cursor, e);
      if (fresh) mountFields(s, e);
    }
    // What a later run of a new region renders goes between its markers.
    if (fresh) cursor = null;
    c.next = (e || s).nextSibling;
    return e ? c.parent : s;
  };
  return {
    __ka: 1,
    mount: () => bind({ parent: document.createDocumentFragment(), next: null }, true),
    adopt: bind,
  };
}

// The boundary shows its fallback until the promise settles; then `set` counts.
function waitFor(thenable, owner, set) {
  const b = krateLookup(SUSPENSE, owner);
  if (b) b.suspend(thenable);
  const again = () => set((n) => n + 1);
  thenable.then(again, again);
}

/** A region that renders what fn returns. */
export function dyn(fn) {
  if (inScene()) return fn;
  const r = region(fn, (v) => v);
  // What it reads, for <Slot>, which renders the element itself.
  r.__read = fn;
  return r;
}

// A region that re-renders only when the branch `pick` selects changes.
function select(pick, build) {
  // The region already skips equal selections, so this needs no memo.
  const r = region(pick, build);
  r.__read = () => build(pick());
  return r;
}

/** The value of a `children` prop a component tests: what a region renders. */
export function kids(v) {
  while (v && v.__read) v = withVNodes(v.__read);
  return v;
}

/** `test ? a : b` */
export function cond(test, a, b) {
  if (inScene()) return () => (test() ? a() : b ? b() : null);
  return select(() => !!test(), (s) => (s ? a() : b ? b() : null));
}

/** `test && a`: a falsy test renders its own value. */
export function and(test, a) {
  if (inScene()) return () => test() && a();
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
  if (inScene()) return () => test() || b();
  return select(
    () => {
      const v = test();
      return v || false;
    },
    (s) => (s === false ? b() : s),
  );
}

const NULLISH = {};

/** `test ?? b` */
export function nullish(test, b) {
  if (inScene()) return () => test() ?? b();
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
  if (inScene()) return () => (key(), build());
  return select(key, () => build());
}

/** A `.map()` list; mode 1 passes the item and index as getters. */
export function list(items, key, render, mode) {
  // A renderer reconciles the rows itself (and passes getters in mode 1).
  if (inScene()) return krateList(items, key, render, mode);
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
      waitFor(err.thenable, owner, setRetry);
      return last;
    }
  };
  const row = capture(render);
  const any = (...args) => krateRefsBatch(() => row(...args));
  // The runtime makes no index for rows that do not take one.
  return krateList(read, key, render.length === 1 ? (item) => any(item) : any, mode);
}

/**
 * The value a component renders when it is not a single element. The
 * runtime unmounts the instance with its nodes (krateOwn, applied by h()).
 */
export function root(value) {
  if (inScene()) return value;
  return owned(value);
}

/**
 * The next `count` elements of a page's root, which are as the server
 * rendered them for good (see compact.rs).
 */
export function still(count) {
  return {
    __ka: 1,
    mount: () => document.createDocumentFragment(),
    adopt(c) {
      for (let i = 0; i < count; i++) {
        while (c.next && c.next !== c.end && c.next.nodeType === 8) {
          // Past the markup of a build plugin.
          const plugin = c.next.data === 'krate:plugin';
          while (plugin && c.next && c.next.data !== '/krate:plugin') c.next = c.next.nextSibling;
          c.next = c.next && c.next.nextSibling;
        }
        if (c.next) c.next = c.next.nextSibling;
      }
    },
  };
}

// Elements.

let adoptingCursor;
const ELEMENT = Symbol.for('krate.client.element');

/** A component element: an instance of `type` where it is placed. */
export function el(type, props) {
  if (inScene()) return sceneElement(type, props || {});
  const node = {
    __ka: 1,
    [ELEMENT]: 1,
    type,
    props: props || {},
    mount(parent) {
      const f = document.createDocumentFragment();
      krateRefsBatch(() => appendChild(f, instantiate(node, false), parent));
      return f;
    },
    adopt(c) {
      krateRefsBatch(() => {
        const previous = adoptingCursor;
        let value;
        adoptingCursor = c;
        try {
          value = instantiate(node, true);
        } finally {
          adoptingCursor = previous;
        }
        const retry = c.retry;
        if (retry) {
          delete c.retry;
          const inner = { parent: c.parent, next: c.next, end: retry.end, retryOwner: retry.owner };
          adoptValue(value, inner);
          removeRest(inner, retry.end);
          c.next = retry.end.nextSibling;
        } else {
          adoptValue(value, c);
        }
      });
    },
  };
  return node;
}

/**
 * A component element of a dev build with source locations: the elements its
 * instance creates name its call site, before those of the components inside
 * it. Adopted elements have theirs from the server.
 */
export function located(node, site) {
  const { mount } = node;
  if (mount) {
    node.mount = (parent) => {
      const f = mount(parent);
      for (const e of f.children) {
        const inner = e.getAttribute('data-krate-comp');
        e.setAttribute('data-krate-comp', inner ? site + ';' + inner : site);
      }
      return f;
    };
  }
  return node;
}

// Renders an element's instance. One that suspends (it read a pending
// promise) is a placeholder that renders it again once the promise settles,
// and holds the nearest Suspense boundary meanwhile.
function instantiate(node, virtual) {
  const owner = krateGetOwner();
  // A previous placement may have read its children in DOM mode. Reading
  // the same memoized nodes again would move them out of the first parent.
  // Give the getter a fresh receiver while preserving live prop descriptors.
  let input = node.props;
  const children = onceCache.get(input)?.get('children');
  if (children && (children instanceof Node || (Array.isArray(children) && children.some(c => c instanceof Node)))) {
    input = Object.create(Object.getPrototypeOf(input), Object.getOwnPropertyDescriptors(input));
  }
  let attempt;
  const render = () => typeof node.type === 'string'
    ? h(node.type, input, input.children)
    : h((props) => {
    attempt = krateGetOwner();
    const type = node.type;
    // The instance is named after its component for error messages.
    if (attempt && typeof type === 'function') attempt.__kname = nameOf(type);
    return (type.__kplain || type)(props);
  }, input);
  try {
    return virtual ? withVNodes(render) : withDOM(render);
  } catch (err) {
    if (attempt) krateUnmount(attempt);
    if (isSuspend(err)) return placeholder(err.thenable, () => withOwner(owner, () => instantiate(node, false)), owner);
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
  retry = krateHosted(retry);
  const marker = document.createComment('');
  const boundary = krateLookup(SUSPENSE, owner);
  let disposed = false;
  krateTrackNode(marker, () => { disposed = true; });
  const settle = () => {
    if (disposed || !marker.parentNode) return;
    const next = retry();
    krateRefsBatch(() => {
      const f = document.createDocumentFragment();
      withDOM(() => appendChild(f, next));
      if (marker.parentNode) marker.parentNode.replaceChild(f, marker);
    });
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
    const replacement = props && Object.prototype.hasOwnProperty.call(props, 'children');
    return { ...element, props: spread(element.props, props), children: children.length ? children : replacement ? [props.children] : element.children };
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

function childList(children) {
  if (children == null) return [];
  return [children].flat(Infinity).map(c => typeof c === 'boolean' || c === undefined ? null : c);
}

/** React's Children helpers. */
export const Children = {
  map(children, fn, context) {
    if (children == null) return children;
    const out = [];
    childList(children).forEach((c, i) => {
      const result = fn.call(context, c, i);
      if (Array.isArray(result)) flatten(result, out);
      else if (result != null) out.push(result);
    });
    return out;
  },
  forEach(children, fn, context) {
    childList(children).forEach((c, i) => fn.call(context, c, i));
  },
  count(children) {
    return childList(children).length;
  },
  toArray(children) {
    return flatten(children, []);
  },
  only(children) {
    if (!isValidElement(children)) throw new Error('React.Children.only expected to receive a single React element child.');
    return children;
  },
};

// Props.

export function dispatch(get) {
  return function (event) {
    const handler = get();
    if (typeof handler === 'function') return handler.call(this, event);
  };
}

// Resolve both keys and values against the current spread sources.
function propsView(parts, omit = []) {
  function source(key) {
    if (!omit.includes(key)) {
      for (let i = parts.length - 1; i >= 0; i--) {
        const part = parts[i]();
        if (part != null && Object.prototype.propertyIsEnumerable.call(part, key)) return part;
      }
    }
  }
  return new Proxy({}, {
    get: (_, key) => source(key)?.[key],
    has: (_, key) => source(key) !== undefined,
    ownKeys: () => [...new Set(parts.flatMap(read => Object.keys(read() ?? {})))].filter(k => !omit.includes(k)),
    getOwnPropertyDescriptor: (_, key) => source(key) === undefined ? undefined :
      { configurable: true, enumerable: true, get: () => source(key)?.[key] },
  });
}

export function spread(...parts) {
  return propsView(parts.map(part => () => part));
}

export function liveProps(get) {
  return propsView([get]);
}

const onceCache = new WeakMap();

/** A prop computed on its first read (markup props and children). */
export function once(obj, key, fn) {
  let m = onceCache.get(obj);
  if (!m) onceCache.set(obj, (m = new Map()));
  if (!m.has(key)) m.set(key, fn());
  return m.get(key);
}

// Whether a value was made for its caller: a function, an instance, or an
// object that holds functions or getters.
const isMade = (v) => {
  if (typeof v === 'function') return true;
  if (!v || typeof v !== 'object' || [Array, Date, Map, Set].some((t) => v instanceof t)) return false;
  const proto = Object.getPrototypeOf(v);
  return !!proto && proto !== Object.prototype;
};

/**
 * What a call the compiler cannot see through gives, as a getter: something
 * it made is kept, data is read again when what the call read changes.
 */
export function now(read) {
  const get = krateDerived(read);
  const v = untrack(get);
  const parts = v && typeof v === 'object' ? Object.values(Object.getOwnPropertyDescriptors(v)) : [];
  return isMade(v) || parts.some((p) => p.get || isMade(p.value)) ? () => v : get;
}

/** A prop such a call gives, read first when the component does. */
export function nowProp(obj, key, read) {
  return once(obj, key, () => now(read))();
}

/** The props of `src` except `omit`, read live (`{ a, ...rest }`). */
export function rest(src, omit) {
  return propsView([() => src], omit);
}

/** A prop with a default: `({ a = 1 })`. */
export function dflt(v, d) {
  return v === undefined ? d() : v;
}

/** useState's initial value: a function is called. */
export function init(v) {
  return typeof v === 'function' ? v() : v;
}

/** State a region creates: made on its first run, kept with the component. */
export function keep() {
  const owner = krateGetOwner();
  let made;
  return (make) => (made ||= [untrack(() => withOwner(owner, make))])[0];
}

// Refs. The runtime attaches an element's ref once the element is in the
// document with its children (krateRefsBatch), and a ref callback is a
// scope: effects it creates live until the ref detaches.

/** An element's ref. */
export function ref(r) {
  return r;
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
    createEffect(() => {
      const r = get();
      untrack(() => {
        if (undo) undo();
        undo = r ? krateSetRef(r, el) : null;
      });
    });
    return () => {
      if (undo) undo();
    };
  };
}

// A form action in a spread, bound as `formAction` binds a written one. The
// submit listener comes with the action itself, so this adds no import to
// pages that only spread attributes.
function bindSpreadAction(el, view, key) {
  el.__krateFormAction = () => view[key];
  const names = el.tagName === 'FORM' ? ['action', 'method'] : ['formaction', 'formmethod'];
  for (const name of [...names, 'data-krate-action']) el.removeAttribute(name);
}

function applySpread(el, view) {
  const restore = fieldEdit(el);
  krateSpread(el, () => {
    const out = Object.create(null);
    for (const key of Object.keys(view)) {
      const value = view[key];
      // Here a function is the action to run on submit, not a value to read.
      if (typeof value === 'function' && (key === 'action' || key === 'formAction')) {
        bindSpreadAction(el, view, key);
        continue;
      }
      out[key] = typeof value === 'function' && !/^on[a-z]/i.test(key) && key !== 'ref' ? value() : value;
    }
    return out;
  });
  if (restore) restore();
}

function nextElement(c) {
  let n = c.next;
  while (n && n !== c.end && n.nodeType === 8) {
    if (n.nodeValue === 'krate:plugin') {
      n = n.nextSibling;
      while (n && n !== c.end && !(n.nodeType === 8 && n.nodeValue === '/krate:plugin')) n = n.nextSibling;
      n = n && n !== c.end ? n.nextSibling : n;
    } else {
      n = n.nextSibling;
    }
  }
  return n;
}

/** A spread that can change, applied to the element. */
export function spreadRef(...parts) {
  const view = spread(...parts);
  return (el) => {
    if (!el) return;
    // Live spread bindings attach at ref commit, after element adoption.
    applySpread(el, view);
  };
}

/**
 * An intrinsic element with a live spread: attributes apply synchronously
 * during mount or adoption so sibling inline scripts and DOM queries see
 * them before krateRefsCommit runs. Any ref inside the spread still goes
 * through krateAttachRef and commits with the batch.
 */
export function spreadEl(parts, tag, props, ...children) {
  const view = spread(...parts);
  const owner = krateGetOwner();
  const kids = children.length ? children : 'children' in view ? [dyn(() => view.children)] : children;
  const v = h(tag, props, ...kids);
  if (v.__kv !== 1) {
    if (v && v.nodeType === 1) withOwner(owner, () => applySpread(v, view));
    return v;
  }
  const mount = () => {
    const el = withOwner(owner, () => withDOM(() => h(tag, props, ...kids)));
    if (el && el.nodeType === 1) withOwner(owner, () => applySpread(el, view));
    return el;
  };
  return {
    __ka: 1,
    mount,
    adopt(c) {
      const el = nextElement(c);
      if (!el || el === c.end || el.nodeType !== 1 || el.localName.toLowerCase() !== v.tag.toLowerCase()) {
        safeInsertAt(c, mount());
        return;
      }
      const restore = fieldEdit(el);
      adoptValue(v, c);
      withOwner(owner, () => applySpread(el, view));
      if (restore) restore();
    },
  };
}

/**
 * `dangerouslySetInnerHTML` that can change. An element the server
 * rendered keeps its markup at first (the browser serializes parsed HTML
 * differently from the source string, so comparing would rebuild the same
 * content); later values replace it.
 */
export function innerHTML(get) {
  return (el) => {
    if (!el) return;
    let first = el.firstChild != null;
    createEffect(() => {
      const v = get();
      const html = v && v.__html != null ? String(v.__html) : '';
      if (first) {
        first = false;
        return;
      }
      if (el.innerHTML !== html) el.innerHTML = html;
    });
  };
}

/**
 * Static `dangerouslySetInnerHTML` that the page module leaves out: an
 * element adopted from the server keeps its markup, and one the client
 * creates loads the HTML (`load` imports its module).
 */
export function lazyHTML(load) {
  return (el) => {
    if (!el || el.firstChild != null) return;
    load().then((m) => {
      if (el.firstChild == null) el.innerHTML = m.default;
    });
  };
}

/** `autoFocus`: React focuses the element when it mounts. */
export function autoFocus(get) {
  return (node) => {
    if (node && typeof node.focus === 'function' && untrack(get)) {
      queueMicrotask(() => node.isConnected && node.focus());
    }
  };
}

/**
 * A select's value: the runtime applies `value` and `defaultValue` once the
 * options are in place, so nothing is left to do here.
 */
export function selectValue() {
  return null;
}

/** useImperativeHandle */
export function imperativeHandle(ref, create, deps) {
  createEffectDeps(() => (ref ? krateSetRef(ref, create()) : undefined), deps, 'layout');
}

// Context, through the instance tree (the runtime's owner-based context).

/**
 * createContext. `site` keys it as the island builds key their copies of the
 * module (globalThis.__krateContexts), so a Krate island in the server
 * children of a Preact provider can be given its value.
 */
export function context(defaultValue, site) {
  const ctx = krateCreateContext(defaultValue);
  ctx.use = () => krateContextGetter(ctx)();
  ctx.useContext = ctx.use;
  ctx.Provider = (props) => provide(ctx, () => props.value, () => props.children);
  // Lets a renderer map a provider element back to its context.
  ctx.Provider.__kctxOf = ctx;
  if (site) {
    ctx.__krateSite = site;
    ctx.__krateWorld = 'krate';
    const all = globalThis.__krateContexts || (globalThis.__krateContexts = []);
    if (all.length < 8192) all.push(ctx);
  }
  return ctx;
}

/** Renders `build()` in an instance that provides `ctx` as `get()`. */
export function provide(ctx, get, build) {
  if (inScene()) return globalThis.h(ctx, { get value() { return get(); } }, build());
  const outer = krateLookup(PROVIDED);
  const { value, owner } = krateWithOwner(() => {
    krateProvideContext(ctx, get);
    krateProvide(PROVIDED, outer ? [...outer, [ctx, get]] : [[ctx, get]]);
    return withVNodes(build);
  });
  return krateOwn(owned(value), owner);
}

/** useContext: a getter of the nearest provided value. */
export function useContext(ctx) {
  if (!ctx) return () => undefined;
  return krateContextGetter(ctx);
}

/** `<Ctx.Consumer>{(value) => ...}</Ctx.Consumer>` */
export function consumer(ctx, render) {
  const get = useContext(ctx);
  return dyn(() => (typeof render === 'function' ? render(get()) : null));
}

// `<X.Provider>` and `X.use()` where the compiler cannot know X: a context,
// or a component or store with a part of that name.
const isContext = (x) => !!x && /context/.test(String(x.$$typeof));

export function provider(x, props) {
  return isContext(x) ? provide(x, () => props.value, () => props.children) : el(x.Provider, props);
}

export function consumerPart(x, props) {
  return isContext(x) ? consumer(x, props.children) : el(x.Consumer, props);
}

export function contextUse(x, method) {
  if (isContext(x)) return useContext(x);
  const v = x[method]();
  return () => v;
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
  // The server wrote the content into an inert anchor in this place
  // (`<template data-krate-portal>`): it moves into the container and is
  // adopted there, keeping the server's nodes.
  const adoptServer = (t) => {
    const anchor = document.createComment('');
    anchor[MARK] = 1;
    t.parentNode.replaceChild(anchor, t);
    const container = target();
    if (!container || !container.nodeType) return anchor;
    const [s, e] = markers();
    const f = document.createDocumentFragment();
    f.appendChild(s);
    f.appendChild(t.content);
    f.appendChild(e);
    for (let n = s.nextSibling; n !== e; n = n.nextSibling) n.__kpp = anchor;
    container.appendChild(f);
    const rootEl = document.getElementById('root');
    if (container.nodeType === 1 && !(rootEl && rootEl.contains(container))) krateEventRoot(container);
    const cursor = { parent: container, next: s.nextSibling, end: e };
    krateRefsBatch(() => {
      adoptValue(withVNodes(b), cursor);
      removeRest(cursor, e);
    });
    for (let n = s.nextSibling; n !== e; n = n.nextSibling) n.__kpp = anchor;
    krateTrackNode(anchor, () => {
      for (let n = s; n; ) {
        const next = n === e ? null : n.nextSibling;
        disposeNode(n);
        if (n.parentNode) n.parentNode.removeChild(n);
        n = next;
      }
    });
    return anchor;
  };
  return {
    __ka: 1,
    mount: () => krateRefsBatch(mount),
    adopt(c) {
      dropStale(c);
      const t = c.next;
      if (t && t !== c.end && t.nodeType === 1 && t.localName === 'template' && t.hasAttribute('data-krate-portal')) {
        c.next = t.nextSibling;
        adoptServer(t);
        return;
      }
      safeInsertAt(c, krateRefsBatch(mount));
    },
  };
}

/**
 * `<title>`, `<meta>` and `<link>` rendered in a component: React 19
 * hoists them into the document head.
 */
export function hoist(build) {
  if (inScene()) return build();
  const owner = krateGetOwner();
  const inline = (parent, v) => {
    if (parent?.closest?.('svg,math,noscript')) return true;
    const p = v.props || {};
    const read = (x) => typeof x === 'function' ? x() : x;
    if (read(p.itemProp ?? p.itemprop) != null) return true;
    if (v.tag !== 'link') return false;
    const rel = read(p.rel);
    const href = read(p.href);
    return typeof rel !== 'string' || !rel || typeof href !== 'string' || !href ||
      p.onLoad != null || p.onError != null || (rel === 'stylesheet' && typeof read(p.precedence) !== 'string');
  };
  const mount = (parent) => {
    const v = withOwner(owner, () => withVNodes(build));
    const f = document.createDocumentFragment();
    withOwner(owner, () => withDOM(() => appendChild(f, v, parent)));
    if (inline(parent, v)) return f;
    const anchor = document.createComment('');
    anchor[MARK] = 1;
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
    mount: (parent) => krateRefsBatch(() => mount(parent)),
    adopt(c) {
      dropStale(c);
      const marker = c.next;
      if (marker && marker !== c.end && marker.nodeType === 8 && /^krate-head:\d+$/.test(marker.data)) {
        const node = document.head.querySelector('[data-khead="' + marker.data.slice(11) + '"]');
        if (node) {
          c.next = marker.nextSibling;
          marker[MARK] = 1;
          krateRefsBatch(() => withOwner(owner, () => adoptValue(withVNodes(build), { parent: document.head, next: node, end: node.nextSibling })));
          krateTrackNode(marker, () => {
            disposeNode(node);
            node.remove();
          });
          return;
        }
      }
      // Standalone fragments may still carry metadata inline.
      const n = c.next;
      if (n && n !== c.end && n.nodeType === 1 && /^(title|meta|link)$/.test(n.localName)) {
        const v = withOwner(owner, () => withVNodes(build));
        if (inline(c.parent, v)) {
          adoptValue(v, c);
          return;
        }
        c.next = n.nextSibling;
        n.parentNode.removeChild(n);
      }
      safeInsertAt(c, krateRefsBatch(() => mount(c.parent)));
    },
  };
}

/** flushSync */
export function flushSync(fn) {
  const v = fn ? fn() : undefined;
  krateFlushSync();
  return v;
}

// Suspense. A boundary is provided to the instances under it.

const SUSPENSE = Symbol('krate.client.suspense');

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
function suspenseBoundary(fallback, content) {
  // A renderer handles suspension itself.
  if (inScene()) return globalThis.h('krate-suspense', { fallback: fallback() }, content());
  const owner = krateGetOwner();
  return {
    __ka: 1,
    mount() {
      const [s, e] = markers();
      const f = fragment([s, e]);
      krateRefsBatch(() => start(s, e));
      return f;
    },
    adopt(c) {
      dropStale(c);
      const first = c.next;
      if (first && first.nodeType === 8 && (first.nodeValue || '').indexOf('k:') === 0) {
        const close = '/' + first.nodeValue;
        let n = first;
        while (n && !(n.nodeType === 8 && n.nodeValue === close)) n = n.nextSibling;
        if (n) {
          c.next = n.nextSibling;
          krateRefsBatch(() => start(first, n, first.nodeValue.endsWith(':fallback') ? 'fallback' : 'content'));
          return;
        }
      }
      const [s, e] = markers();
      safeInsertAt(c, s);
      safeInsertAt(c, e);
      krateRefsBatch(() => start(s, e));
    },
  };
  function start(s, e, server) {
    const { owner: inner } = withOwner(owner, () => krateWithOwner(() => {}));
    krateTrackNode(s, () => krateUnmount(inner));
    // Suspensions while the content is first built are collected, then
    // handed to the boundary once it knows which side shows first.
    const layout = { visible: true, effects: new Set() };
    krateProvide(LAYOUT, layout, inner);
    const setVisible = (visible) => {
      if (layout.visible === visible) return;
      layout.visible = visible;
      for (const effect of layout.effects) effect(visible);
    };
    const early = [];
    // Resources load in the browser only: the server had no data to show.
    let loads = false;
    krateProvide(SUSPENSE, { suspend: (t) => early.push(t), load: (t) => (loads = !!early.push(t)) }, inner);
    let fallbackOwner;
    const showFallback = krateHosted((adopt) => {
      fallbackOwner = withOwner(owner, () => krateWithOwner(() => {})).owner;
      const before = adopt ? s : e.previousSibling;
      withOwner(fallbackOwner, () => {
        if (adopt) adoptRange(withVNodes(fallback), s, e);
        else {
          const fragment = document.createDocumentFragment();
          withDOM(() => appendChild(fragment, fallback()));
          e.parentNode.insertBefore(fragment, e);
        }
      });
      const nodes = [];
      for (let n = before.nextSibling; n && n !== e; n = n.nextSibling) nodes.push(n);
      return nodes;
    });
    krateTrackNode(s, () => { if (fallbackOwner) krateUnmount(fallbackOwner); });
    const body = document.createDocumentFragment();
    // A copy of the server content, shown if the client's render of it
    // suspends (see below).
    const serverCopy = [];
    if (server === 'content') for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) serverCopy.push(n.cloneNode(true));
    withOwner(inner, () => {
      if (server === 'content') adoptRange(withVNodes(content), s, e);
      else withDOM(() => appendChild(body, content()));
    });
    let shown = null;
    // The content is out of the document until it is revealed: its onMount
    // callbacks and effects wait for that.
    if (early.length) krateSetOwnerShown(inner, false);
    if (loads && server === 'content') {
      while (s.nextSibling !== e) body.appendChild(s.nextSibling);
      server = undefined;
    }
    if (early.length && server === 'content') {
      // Server content whose client render suspends (data the client loads
      // again): as in React, the server markup stays until the content is
      // ready, instead of the fallback.
      while (s.nextSibling !== e) body.appendChild(s.nextSibling);
      for (const n of serverCopy) e.parentNode.insertBefore(n, e);
      shown = serverCopy;
      setVisible(false);
    } else if (early.length) {
      setVisible(false);
      shown = showFallback(server === 'fallback');
      noteFallbackShown();
    } else if (server !== 'content') {
      if (server) removeRest({ parent: e.parentNode, next: s.nextSibling }, e);
      e.parentNode.insertBefore(body, e);
    }
    let revealed = !early.length;
    const hidden = new Map();
    const hide = (on) => {
      if (!on) {
        for (const [node, value] of hidden) {
          if (node.nodeType === 3) node.data = value;
          else node.style.setProperty('display', ...value);
        }
        hidden.clear();
        return;
      }
      for (let n = s.nextSibling; n && n !== e; n = n.nextSibling) {
        if (n.nodeType === 1) {
          hidden.set(n, [n.style.display, n.style.getPropertyPriority('display')]);
          n.style.setProperty('display', 'none', 'important');
        } else if (n.nodeType === 3) {
          hidden.set(n, n.data);
          n.data = '';
        }
      }
    };
    const swap = (show) => {
      const parent = s.parentNode;
      if (!parent || e.parentNode !== parent) return;
      if (!revealed) {
        if (!show) return;
        revealed = true;
        for (let n = s.nextSibling; n && n !== e; ) {
          const next = n.nextSibling;
          disposeNode(n);
          parent.removeChild(n);
          n = next;
        }
        if (fallbackOwner) krateUnmount(fallbackOwner);
        fallbackOwner = shown = null;
        parent.insertBefore(body, e);
        setVisible(true);
        krateRefsCommit();
        krateSetOwnerShown(inner, true);
        return;
      }
      if (!show) {
        setVisible(false);
        hide(true);
        shown = showFallback(false);
      } else {
        if (fallbackOwner) krateUnmount(fallbackOwner);
        fallbackOwner = null;
        for (const n of shown || []) {
          disposeNode(n);
          if (n.parentNode) n.parentNode.removeChild(n);
        }
        shown = null;
        hide(false);
        setVisible(true);
      }
    };
    const boundary = createBoundary('client', swap, { anchor: s, initialContent: early.length === 0 });
    krateProvide(SUSPENSE, boundary, inner);
    for (const t of early) boundary.suspend(t);
  }
}

// With <Suspense> in the app, a resource that is read while it loads suspends
// the boundary around the read, else the one around where it was created.
export const suspense = /* @__PURE__ */ (() => {
  globalThis.__krateSuspenseHook = {
    current: () => krateGetOwner(),
    suspend: (creator, promise) => {
      const b = krateLookup(SUSPENSE, krateGetOwner()) || (creator && krateLookup(SUSPENSE, creator));
      if (b && promise) (b.load || b.suspend).call(b, promise);
    },
  };
  return suspenseBoundary;
})();

// Class components.

/** A component's source name, which minification would lose. */
export function named(fn, name) {
  if (fn && !fn.displayName) fn.displayName = name;
}

/**
 * Marks a function that may be a component though it has no markup or hooks:
 * it returns a text, its children or nothing. It is not compiled, as other
 * code may call it. As a component it is a region, which runs it again when
 * the props it reads change.
 */
export function plain(fn, name) {
  named(fn, name);
  fn.__kplain = (props) => dyn(() => fn(props));
}

function nameOf(type) {
  return (type && (type.displayName || type.name)) || 'Component';
}

/**
 * The instance behind a lowered class component: the runtime's class
 * controller, in an owner attached to the component instance, so the
 * error-boundary tree follows the component instances.
 */
export function classInstance(props, getState, setState, spec) {
  if (!routeError) routeError = (err, owner, type) => krateHandleError(err, owner, nameOf(type));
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
  const owner = createOwner(spec.name || 'Component', componentOwner());
  if (spec.getDerivedStateFromError && adoptingCursor) {
    const marker = adoptingCursor.next;
    if (marker && marker !== adoptingCursor.end && marker.nodeType === 8 && marker.data.startsWith('krate-catch:')) {
      adoptingCursor.next = marker.nextSibling;
      if (marker.data === 'krate-catch:retry') {
        let depth = 1;
        for (let n = marker.nextSibling; n && n !== adoptingCursor.end; n = n.nextSibling) {
          if (n.nodeType !== 8) continue;
          if (n.data === 'krate-catch:retry') depth++;
          if (n.data === '/krate-catch' && --depth === 0) {
            adoptingCursor.retry = { end: n, owner };
            break;
          }
        }
      }
    }
  }
  attachOwner(owner);
  const inst = runWithOwner(owner, () => __krateClass(props, getState, setState, spec));
  onCleanup(() => unmountOwner(owner));
  return inst;
}

/**
 * An effect's setup. The runtime routes what it throws (and React's update
 * depth error) to the nearest error boundary of the component instance.
 */
const LAYOUT = Symbol('layout');

export function layoutEffect(fn) {
  const owner = krateGetOwner();
  const boundary = krateLookup(LAYOUT, owner);
  if (!boundary) return fn;
  return () => {
    let cleanup;
    const toggle = (visible) => withOwner(owner, () => {
      if (visible) cleanup = fn();
      else {
        const previous = cleanup;
        cleanup = undefined;
        if (typeof previous === 'function') previous();
      }
    });
    if (boundary.visible) toggle(true);
    boundary.effects.add(toggle);
    return () => {
      boundary.effects.delete(toggle);
      toggle(false);
    };
  };
}

export function guard(fn) {
  return fn;
}

// Actions.

/** A function form action (`<form action={fn}>`, `formAction={fn}`). */
export function formAction(get) {
  return (node) => {
    if (!node) return;
    const form = node.tagName === 'FORM';
    const attr = form ? 'action' : 'formaction';
    const method = form ? 'method' : 'formmethod';
    let saved;
    krateTrackNode(node, createEffect(() => {
      const value = get();
      if (typeof value === 'function') {
        if (saved === undefined) saved = node.getAttribute(method);
        __krateBindFormAction(node, get);
        return;
      }
      if (saved != null) node.setAttribute(method, saved);
      saved = undefined;
      if (typeof value === 'string') node.setAttribute(attr, krateSanitizeAttr(attr, value));
      else node.removeAttribute(attr);
    }));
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
    // Attached (in a microtask at the latest) once the node is in its form.
    krateRefsBatch(() => krateAttachRef(value, status.ref, undefined, 'now'));
  }
  return value;
}

// Attributes.

/** An attribute set through the DOM (an option's value). */
export function attr(name, get) {
  return (node) => {
    if (!node) return;
    createEffect(() => {
      const v = get();
      if (v == null || v === false) node.removeAttribute(name);
      else node.setAttribute(name, v === true ? '' : String(v));
    });
  };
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
  // Refs attach when the whole tree is bound, as in React's commit.
  krateRefsBatch(() => {
    const tree = withVNodes(() => el(Component, props || {}));
    const c = { parent: node, next: node.firstChild };
    adoptValue(tree, c);
    removeRest(c, null);
  });
  krateMountFields(node);
}

export { createSignal };

export function callbackDeps(build, deps) {
  const read = createMemoDeps(build, deps);
  createEffect(() => { read(); });
  return read;
}

export function image(props) {
  const attrs = {};
  for (const name of Object.keys(props)) {
    if (['priority', 'quality', 'placeholder', 'blurDataURL', 'loader', 'unoptimized', 'fill', 'layout', 'objectFit', 'objectPosition', 'lazyBoundary', 'lazyRoot', 'onLoadingComplete', 'children'].includes(name)) continue;
    if (name === 'src') attrs.src = () => props.src?.src ?? props.src;
    else if (name === 'ref' || /^on[a-z]/i.test(name)) attrs[name] = props[name];
    else attrs[name] = () => props[name];
  }
  if (!('fetchpriority' in props || 'fetchPriority' in props)) attrs.fetchpriority = () => props.priority ? 'high' : null;
  if (!('loading' in props)) attrs.loading = () => props.priority ? null : 'lazy';
  if (!('decoding' in props)) attrs.decoding = () => props.priority ? null : 'async';
  return builtTag(props, 'picture', () => h('img', attrs));
}

// Compiler-generated getters read reactive props. Event handlers and refs
// also need a live element even when their identity is constant.
function hasBindings(props) {
  return Object.keys(props).some((key) => key === 'ref' || /^on[A-Z]/.test(key) ||
    Object.getOwnPropertyDescriptor(props, key)?.get);
}

function builtTag(props, tag, make, bind, known) {
  const live = hasBindings(props);
  const mount = () => {
    const f = document.createDocumentFragment();
    withDOM(() => appendChild(f, make()));
    return f;
  };
  return {
    __ka: 1,
    mount,
    adopt(c) {
      const n = c.next;
      if (n && n !== c.end && n.nodeType === 1 &&
          (n.localName === tag || (tag === 'svg' && n.localName === 'span'))) {
        c.next = n.nextSibling;
        if (known && !known() && !live) return;
        if (live && bind) bind(n);
        else if (live || n.localName !== tag) n.replaceWith(mount());
        return;
      }
      adoptValue(withVNodes(make), c);
    },
  };
}

export function syntaxHighlight(props) {
  const text = () => String(props.children ?? '').trim();
  const make = () => h('pre', {
    class: () => props.lang ? 'chroma' : null,
    'data-highlight-lines': () => props.highlight || null,
  }, h('code', { class: () => props.lang ? 'language-' + props.lang : null }, text));
  return builtTag(props, 'pre', make, (pre) => {
    const code = pre.querySelector('code');
    if (!code) return;
    let previous;
    krateTrackNode(pre, createEffect(() => {
      const current = text();
      const lang = props.lang;
      if (lang) {
        pre.className = 'chroma';
        code.className = 'language-' + lang;
      } else {
        pre.removeAttribute('class');
        code.removeAttribute('class');
      }
      if (props.highlight) pre.setAttribute('data-highlight-lines', props.highlight);
      else pre.removeAttribute('data-highlight-lines');
      // Keep highlighted tokens until the source changes.
      if (previous !== current && (previous !== undefined || !code.childElementCount)) code.textContent = current;
      previous = current;
    }));
  });
}

function iconTag(props, find) {
  const make = () => {
    const asset = find(props.name);
    if (!asset) return h('span', {});
    const attrs = { ...asset[0] };
    for (const key of Object.keys(props)) {
      if (key === 'name' || key === 'children') continue;
      if (key === 'size') attrs.width = attrs.height = props.size;
      else attrs[key] = props[key];
    }
    attrs.dangerouslySetInnerHTML = { __html: asset[1] };
    return h('svg', attrs);
  };
  // The server's icon stays until another one, or another size, shows. An
  // empty span stands for one the build did not know.
  const bind = (el) => {
    let shown;
    const dispose = createEffect(() => {
      const next = withDOM(make);
      if (shown ? !next.isEqualNode(shown) : next.localName === 'svg' && el.localName !== 'svg') {
        el.replaceWith(next);
        el = next;
        // The first run ends before there is a dispose: tracked below.
        if (shown) krateTrackNode(el, dispose);
      }
      shown = next;
    });
    krateTrackNode(el, dispose);
  };
  const plain = !Object.keys(props).some((key) => key === 'ref' || /^on[A-Z]/.test(key));
  return builtTag(props, 'svg', hasBindings(props) ? () => dyn(() => withDOM(make)) : make,
    plain ? bind : undefined, () => find(props.name));
}

// An <Icon> whose names are written on it: the build puts the sanitized SVG
// ([attributes, markup]) in place of each name, so it ships with the code
// that shows it. A name it could not resolve stays a string.
const written = (name) => (name && typeof name === 'object' ? name : undefined);

export function icon(props) {
  return iconTag(props, written);
}

// Any other <Icon>. The build fills the table with what browser code can name.
const iconAssets = new Map();

export function iconNamed(props) {
  return iconTag(props, (name) => written(name) || iconAssets.get(name));
}

// The markup helpers of a CSS scope whose parts are in other components
// (the bundler's scope rewrite). They return what the server render's
// helpers return (krate-ir lower/host/css_scope.rs), so the browser
// builds the markup it adopts.
function cssToken(s) {
  let t = '';
  for (const ch of String(s)) {
    const l = ch.toLowerCase();
    t += l.length === 1 && /[a-z0-9]/.test(l) ? l : '-';
  }
  t = t.replace(/^-+|-+$/g, '');
  return t || 'x';
}

function cssPrim(v) {
  return typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' ? String(v) : undefined;
}

export function cssScope(scope, d, token, props, label) {
  if (!scope || !d) return scope;
  const k = d.k, c = d.c, tok = String(token);
  let initial = d.i;
  let flags = [];
  if (props) {
    let chosen = props.defaultValue;
    if (chosen === undefined) chosen = props.value;
    if (Array.isArray(chosen)) flags = chosen.map(cssPrim).filter((v) => v !== undefined);
    else if (cssPrim(chosen) !== undefined) initial = cssPrim(chosen);
    else if (props.defaultOpen === true) initial = k === 'toggle' ? 'true' : undefined;
  }
  if (k === 'flags' && initial) {
    flags.push(initial);
    initial = undefined;
  }
  const lbl = cssPrim(label);
  const choice = k === 'choice' || k === 'group' || k === 'range';
  const opt = (v) => (v === undefined || v === null ? 'on' : cssPrim(v));
  const radioId = (o) => tok + '-r-' + cssToken(o);
  const checkId = (o) => (k === 'toggle' ? tok + '-c' : tok + '-c-' + cssToken(o));
  const panelId = (o) => tok + '-p-' + cssToken(o);
  const off = (o) => !!d.d && d.d.includes(o);
  const hidden = (a) => {
    if (d.n) a.name = d.n;
    if (d.tr) {
      a['aria-hidden'] = 'true';
      a.tabindex = '-1';
    }
    return a;
  };
  const join = (user, own) => (cssPrim(user) && String(user).trim() ? user + ' ' + own : own);
  scope.$root = () => {
    const a = { class: c, style: 'display:contents' };
    if (d.kz) a['data-kz'] = d.kz;
    return a;
  };
  scope.$sentinel = () => {
    if (k === 'group') {
      const a = hidden({ type: 'radio', class: 'krc-h ' + c + '-r-x', name: tok + '-r', id: radioId(''), value: '' });
      if (d.nr) a['data-ka'] = 'x';
      if (initial === '') a.defaultChecked = true;
      return a;
    }
    if (k === 'toggle') {
      const a = hidden({ type: 'checkbox', class: 'krc-h ' + c + '-c', name: checkId('on'), id: checkId('on') });
      if (initial === 'true') a.defaultChecked = true;
      return a;
    }
    return null;
  };
  // The first kind of part that asks for an option's input renders it: a
  // trigger, or the panel of an option no trigger rendered before it.
  const owners = new Map();
  const input = (v, panel) => {
    const o = opt(v);
    if (o === undefined || k === 'toggle' || (panel && o === '' && k === 'group')) return null;
    if (!owners.has(o)) owners.set(o, panel);
    if (owners.get(o) !== panel) return null;
    if (initial === undefined) initial = o;
    let a;
    if (choice) {
      a = hidden({ type: 'radio', class: 'krc-h ' + c + '-r-' + cssToken(o), name: tok + '-r', id: radioId(o), value: o });
      if (initial === o) a.defaultChecked = true;
    } else {
      a = hidden({ type: 'checkbox', class: 'krc-h ' + c + '-c-' + cssToken(o), name: checkId(o), id: checkId(o), value: o });
      if (flags.includes(o)) a.defaultChecked = true;
    }
    if (off(o)) a.disabled = true;
    return a;
  };
  scope.$radio = (v) => input(v, false);
  scope.$own = (v) => input(v, true);
  const label_ = (v, alt, slot) => {
    const o = opt(v);
    if (o === undefined) return null;
    if (alt && (k !== 'group' || o === '')) return null;
    const a = { [slot ? 'data-kfor' : 'for']: alt ? radioId('') : choice ? radioId(o) : checkId(o) };
    if (!alt && off(o)) a['aria-disabled'] = 'true';
    if (d.tr) {
      a['data-ka'] = alt ? 'a' : 't';
      a.role = d.tr;
      if (d.hp) a['aria-haspopup'] = d.hp;
      if (d.se) a['aria-expanded'] = alt || initial === o ? 'true' : 'false';
      if (choice) a['aria-controls'] = panelId(o);
    }
    return a;
  };
  scope.$label = (v, slot) => label_(v, false, slot);
  scope.$alt = (v) => label_(v, true);
  scope.$cls = (v, user) => join(user, k === 'toggle' ? c + '-t' : c + '-t-' + cssToken(opt(v) || ''));
  scope.$altCls = (v, user) => {
    const t = cssToken(opt(v) || '');
    return join(user, k === 'toggle' ? c + '-t' : c + '-t-' + t + ' ' + c + '-ta-' + t);
  };
  scope.$close = (slot) => {
    const a = { [slot ? 'data-kfor' : 'for']: k === 'toggle' ? checkId('on') : radioId('') };
    if (d.tr) {
      a['data-ka'] = 'c';
      a.role = d.it || 'button';
    }
    return a;
  };
  scope.$closeCls = (user) => join(user, k === 'toggle' ? c + '-t' : c + '-t-x');
  scope.$wrap = (v) => {
    if (k === 'toggle') return c + (v === false ? '-n-on' : '-p-on');
    return c + '-p-' + cssToken(opt(v) || '');
  };
  scope.$live = (user) => ({ class: join(user, 'krc-live') });
  scope.$panel = (v) => {
    const a = {};
    if (!d.nr) return a;
    a.id = panelId(opt(v) || '');
    a['data-ka'] = 'p';
    const pr = d.pr;
    if (pr) {
      a.role = pr;
      if (d.m && (pr === 'dialog' || pr === 'alertdialog')) a['aria-modal'] = 'true';
      if (pr === 'dialog' || pr === 'alertdialog' || pr === 'menu') {
        a.tabindex = '-1';
        if (lbl) a['aria-label'] = lbl;
      }
    }
    return a;
  };
  return scope;
}

// <Slot> (asChild): the single child element with the Slot's props merged
// in as Radix does: the child's own props win, classes are joined (the
// Slot's first), styles merged and event handlers both run.
const slotValue = (v) => (typeof v === 'function' ? v() : v);
export function Slot(props) {
  let child = props.children, siblings, index;
  for (let i = 0; i < 8; i++) {
    if (child && typeof child.__read === 'function') child = withVNodes(child.__read);
    else if (Array.isArray(child)) {
      const nodes = flatten(child, []);
      const at = nodes.findIndex(c => c.type?.__krateSlottable);
      if (at === -1) child = nodes.find(c => isValidElement(c) || c.__read);
      else {
        siblings = nodes;
        index = at;
        child = nodes[at].props.children;
      }
    } else if (child?.type?.__krateSlottable) child = child.props.children;
    else break;
  }
  if (!isValidElement(child)) return null;
  const cp = child.props || {};
  const merged = {};
  let slotClass;
  for (const k of Object.keys(props)) {
    if (k === 'children') continue;
    const v = props[k];
    if (k === 'class' || k === 'className') {
      slotClass = v;
    } else if (k === 'ref') {
      merged.ref = cp.ref && v && cp.ref !== v ? refs(cp.ref, v) : cp.ref || v;
    } else if (/^on[A-Z]/.test(k) && typeof v === 'function' && typeof cp[k] === 'function') {
      const own = cp[k];
      merged[k] = (...a) => {
        own(...a);
        if (!a[0]?.defaultPrevented) v(...a);
      };
    } else if (k === 'style' && cp.style && v && typeof slotValue(v) === 'object') {
      merged.style = () => ({ ...slotValue(v), ...slotValue(cp.style) });
    } else if (!(k in cp)) {
      merged[k] = v;
    }
  }
  if (slotClass !== undefined) {
    const key = 'class' in cp || !('className' in cp) ? 'class' : 'className';
    const theirs = cp[key];
    merged[key] = () => [slotValue(slotClass), slotValue(theirs)].filter(Boolean).join(' ');
  }
  if (siblings) {
    const content = child.__kv === 1 ? child.children : cp.children;
    siblings.splice(index, 1, ...flatten(content, []));
    return cloneElement(child, merged, ...siblings);
  }
  return cloneElement(child, merged);
}
