// Runtime helpers the compiled client code calls that an older
// @krate/runtime release (0.5.0-rc.21 and before) does not export, built on
// what those releases do export. The facade takes them from here only when
// the installed runtime lacks them. The imports (__rt_*) are added by the
// bundler from the runtime's own modules.
//
// Limits against the current runtime: adoptRange adopts from the range's
// start without a bound at its end, and krateSetOwnerShown records the
// state without holding back the effects of a hidden owner.

// Values provided with no current component.
const ROOT = { provided: null };

function ownerOf(o) {
  const v = o === undefined ? __rt_krateGetOwner() : o;
  return v && typeof v === 'object' ? v : ROOT;
}

export function krateProvide(key, value, owner) {
  const o = ownerOf(owner);
  (o.provided || (o.provided = new Map())).set(key, value);
}

export function krateLookup(key, owner) {
  for (let o = ownerOf(owner); o; o = o === ROOT ? null : o.parent || ROOT) {
    if (o.provided && o.provided.has(key)) return o.provided.get(key);
  }
  return undefined;
}

export function krateProvideContext(ctx, get) {
  krateProvide(ctx, get);
}

export function krateContextGetter(ctx) {
  return krateLookup(ctx) || ctx.useContextLive();
}

function trackOwner(value, owner) {
  const unmount = () => __rt_krateUnmount(owner);
  if (typeof DocumentFragment !== 'undefined' && value instanceof DocumentFragment) {
    for (let i = 0; i < value.childNodes.length; i++) __rt_krateTrackNode(value.childNodes[i], unmount);
  } else if (typeof Node !== 'undefined' && value instanceof Node) {
    __rt_krateTrackNode(value, unmount);
  } else if (Array.isArray(value)) {
    for (const v of value) trackOwner(v, owner);
  }
}

export function krateOwn(value, owner) {
  trackOwner(value, owner);
  return value;
}

export function adoptRange(value, start, end) {
  const c = { parent: end.parentNode, next: start.nextSibling };
  __rt_adoptValue(value, c);
  while (c.next && c.next !== end) {
    const n = c.next;
    c.next = n.nextSibling;
    __rt_disposeNode(n);
    n.parentNode.removeChild(n);
  }
}

let refDepth = 0;

export function krateRefsCommit() {
  if (refDepth === 0) __rt_krateRefsEnter();
}

export function krateRefsBatch(fn) {
  refDepth++;
  try {
    return fn();
  } finally {
    if (--refDepth === 0) krateRefsCommit();
  }
}

export function krateSetOwnerShown(owner, shown) {
  if (owner && typeof owner === 'object') owner.shown = shown;
}

const ATTACHED = Symbol('krate.attachedOwner');

export function attachOwner(owner, instance) {
  krateProvide(ATTACHED, owner, instance);
}

export function componentOwner(instance) {
  return krateLookup(ATTACHED, instance) || null;
}

export function krateHandleError(thrown, instance, name) {
  const b = componentOwner(instance);
  if (!b) return false;
  let stack = name ? '\n    at ' + name : '';
  for (let o = b; o; o = o.parent) stack += '\n    at ' + o.name;
  for (let o = b; o; o = o.parent) {
    if (o.state !== 'mounted' || !o.boundary) continue;
    let handled = false;
    try {
      handled = o.boundary(thrown, { componentStack: stack }, o);
    } catch (next) {
      __rt_handleError(next, o);
      return true;
    }
    if (handled) return true;
  }
  if (typeof console !== 'undefined') console.error(thrown);
  return true;
}

// Older releases schedule all effects in registration order.
export function krateBranchEffect(fn) {
  return __rt_createEffect(fn);
}

// They also run a dropped effect once more when it was queued first.
export function krateHosted(fn) {
  return fn;
}

// Rendering can precede the declarations used by dependency expressions.
// With no observer API on older releases, subscribe to a one-shot signal
// instead. The first update then collects the real dependencies.
export function krateRenderDeps(read) {
  const [ready, setReady] = __rt_createSignal(false);
  const deps = () => (ready() ? read() : []);
  deps.ready = () => setReady(true);
  return deps;
}

// Those releases hold no onMount callback back that a wrapper has to keep.
export function krateMountGate() {
  return (component, run) => run();
}
