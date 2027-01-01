import { createEffect, onCleanup, krateGetOwner, krateSetOwner } from './signal.js';
import { krateWithOwner, krateUnmount } from './effects.js';
import { krateSanitizeAttr } from './slots.js';
import { krateOn, krateControl, krateSetControl } from './events.js';
import { krateAttachRef, krateRefsBatch, krateRefsLeave, type KrateRef } from './refs.js';
import { withBase } from './base-path.js';

export {
  krateOn,
  krateControl,
  krateSetControl,
  krateSynthetic,
  krateEventRoot,
  krateEventName,
  krateMountFields,
} from './events.js';
export type { KrateSyntheticEvent } from './events.js';
export { krateAttachRef, krateSetRef, krateRefsEnter, krateRefsLeave, krateRefsFlush, krateRefsHold } from './refs.js';
export type { KrateRef } from './refs.js';

export type Component<P = {}> = (props: P) => Node | null | undefined;

export type PropsWithChildren<P = {}> = P & { children?: unknown[] };
export type RefCallback = (el: Element) => void;

/** Extracts the Props type from a Component. */
export type ComponentProps<C> = C extends Component<infer P> ? P : never;

// per-node effect tracking
// Reactive props/children create effects that must be disposed when the node is
// removed from the DOM (list items, conditional branches, SPA reconciliation).
// Without this, effects and their closures accumulate for the page's lifetime.

// The disposers are a property of the node: looking a node up in a WeakMap
// costs more than all else a removed row needs.
const TIES = /* @__PURE__ */ Symbol('krate.ties');
type Tied = Node & { [TIES]?: Array<() => void> };

/** Registers `dispose` to run when `node` is disposed (removed by a binding). */
export function krateTrackNode(node: Node, dispose: () => void): void {
  const arr = (node as Tied)[TIES];
  if (arr) arr.push(dispose);
  else (node as Tied)[TIES] = [dispose];
}

/** Register a disposer that runs when `node` (or an ancestor) is disposed. */
export const trackEffect = krateTrackNode;

function trackOwner(value: unknown, owner: unknown): void {
  const unmount = (): void => krateUnmount(owner);
  if (isAdoptable(value)) {
    // A region, list or portal: the nodes it mounts or adopts carry the unmount.
    (value.u || (value.u = [])).push(owner);
    return;
  }
  if (typeof DocumentFragment !== 'undefined' && value instanceof DocumentFragment) {
    // Fragment children are moved out on insertion; track each of them.
    for (let i = 0; i < value.childNodes.length; i++) trackEffect(value.childNodes[i], unmount);
  } else if (typeof Node !== 'undefined' && value instanceof Node) {
    trackEffect(value, unmount);
  } else if (Array.isArray(value)) {
    for (const v of value) trackOwner(v, owner);
  } else if (isVNode(value)) {
    // Not mounted yet: the unmount is registered on the element it becomes.
    (value.u || (value.u = [])).push(owner);
  }
}

// Registers the unmounts of the components a vnode is the root of.
function trackVNodeOwners(v: KrateVNode, el: Node): void {
  if (v.u) for (const o of v.u) trackEffect(el, () => krateUnmount(o));
}

/**
 * Ties component `owner` to what `value` renders: when any node of it is
 * disposed (removed by a binding), the component unmounts. `value` is a node,
 * a virtual node, an adoptable (region, list, portal) or an array of those;
 * an adoptable also mounts or adopts its content with `owner` current, so
 * components it creates are owner's children. h() does this for the value a
 * component returns. Returns value.
 */
export function krateOwn<T>(value: T, owner: unknown): T {
  trackOwner(value, owner);
  return value;
}

// Mounts an adoptable under the component that returned it. The first node
// it renders (a region's or list's start marker, a portal's anchor) stays
// while the content changes, so it carries the component's unmount.
function mountAdoptable(a: KrateAdoptable, parent: Node): Node {
  const u = a.u;
  if (!u) return a.mount(parent);
  const n = withOwner(u[0], () => a.mount(parent));
  trackFirst(n.nodeType === 11 ? n.firstChild : n, u);
  return n;
}

function adoptAdoptable(a: KrateAdoptable, c: AdoptCursor): void {
  const u = a.u;
  if (!u) {
    a.adopt(c);
    return;
  }
  const before = c.next ? c.next.previousSibling : c.parent.lastChild;
  withOwner(u[0], () => a.adopt(c));
  const first = before ? before.nextSibling : c.parent.firstChild;
  trackFirst(first !== c.next ? first : null, u);
}

function trackFirst(n: Node | null, owners: unknown[]): void {
  if (!n) return;
  for (const o of owners) trackEffect(n, () => krateUnmount(o));
}

/**
 * Binds `value` to the nodes between the sibling markers `start` and `end`
 * (both kept): matching nodes are adopted, the rest is rebuilt, and nodes left
 * over are disposed and removed. Re-rendering a region over its own nodes.
 */
export function adoptRange(value: unknown, start: Node, end: Node): void {
  const c: AdoptCursor = { parent: end.parentNode as Node, next: start.nextSibling, end };
  adoptValue(value, c);
  removeRest(c, end);
}

/**
 * Binds the ref returned by `get` to `el` (hydration `ref={...}`). The ref is
 * re-bound (old detached, new attached) when the value read by `get` changes
 * identity, and released when the owning scope or the node is disposed.
 * `assign` handles plain-variable targets.
 */
export function krateBindRef(el: Element, get: (() => KrateRef) | null, assign?: (v: unknown) => void): () => void {
  let first = true;
  const dispose = createEffect(() => {
    // The first binding happens during hydration and is queued until every
    // component has bound its DOM; a later re-bind attaches at once.
    const release = krateAttachRef(el, get ? get() : undefined, assign, first ? 'defer' : undefined);
    first = false;
    onCleanup(release);
  });
  trackEffect(el, dispose);
  return dispose;
}

/** Dispose all effects registered for a node and its subtree. */
export function disposeNode(node: Node): void {
  const arr = (node as Tied)[TIES];
  if (arr) {
    for (let i = 0; i < arr.length; i++) arr[i]();
    arr.length = 0;
  }
  let child = node.firstChild as Node | null;
  if (!child) return;
  // islands.js overrides childNodes to [] on <krate-children> so nested
  // islands survive hide/show. Without that the siblings are followed: each
  // childNodes is a new object.
  if (Object.prototype.hasOwnProperty.call(node, 'childNodes')) {
    node.childNodes.forEach(disposeNode);
    return;
  }
  while (child) {
    const next: Node | null = child.nextSibling;
    disposeNode(child);
    // A disposer can take out the next one, or this one.
    child = child.parentNode === node ? child.nextSibling : next;
  }
}

// Exit animations
// An exit hook (installed by an animation library such as @krate/motion) can
// keep an element that a conditional or a list removes in the document until
// its exit animation has run. The runtime asks it for each element it is
// about to remove; a kept element is disposed and removed when the hook calls
// `done`.

/** Decides whether a leaving element stays for an exit animation. */
export interface KrateExitHook {
  /** Returns true to keep `el` in the document; it calls `done` when the exit has finished. */
  exit(el: Element, done: () => void): boolean;
  /** `el`, kept for its exit, is shown again by a conditional before `done` ran. */
  cancel?(el: Element): void;
}

let exitHook: KrateExitHook | null = null;

/** Whether an exit hook is installed (internal). */
export function krateHasExitHook(): boolean {
  return exitHook !== null;
}

/** Installs (or with null, removes) the exit hook. */
export function krateSetExitHook(hook: KrateExitHook | null): void {
  exitHook = hook;
}

/**
 * Disposes `node` and removes it from `parent`, unless the exit hook keeps it:
 * then that happens when its exit animation has finished.
 */
export function krateRemoveNode(parent: Node, node: Node): void {
  if (exitHook && node.nodeType === 1) {
    let finished = false;
    const kept = exitHook.exit(node as Element, () => {
      if (finished) return;
      finished = true;
      disposeNode(node);
      if (node.parentNode) node.parentNode.removeChild(node);
    });
    if (kept) return;
  }
  disposeNode(node);
  parent.removeChild(node);
}

interface KeptForExit {
  el: Element;
  done: boolean;
}

const keptByPlaceholder = /* @__PURE__ */ new WeakMap<Comment, KeptForExit>();

/**
 * For a conditional branch swapped out of the document: when the exit hook
 * keeps `el`, a placeholder takes its place in `into` (the detached branch)
 * and `el` stays in the document until its exit finishes, then moves to the
 * placeholder's place. Returns false when `el` should move now.
 */
export function krateKeepForExit(el: Element, into: Node): boolean {
  // A row without markers stands for itself in its list, so it moves along.
  if (!exitHook || (el as { __kr?: 1 }).__kr) return false;
  const ph = document.createComment('');
  const rec: KeptForExit = { el, done: false };
  const kept = exitHook.exit(el, () => {
    if (rec.done) return;
    rec.done = true;
    const p = ph.parentNode;
    if (p) {
      p.replaceChild(el, ph);
      if (!el.isConnected) krateRefsLeave(el);
    } else if (el.parentNode) {
      el.parentNode.removeChild(el);
    }
  });
  if (!kept) return false;
  keptByPlaceholder.set(ph, rec);
  into.appendChild(ph);
  return true;
}

/**
 * Puts elements still running their exit back in place of their placeholders
 * in `frag` (a branch shown again) and tells the exit hook.
 */
export function krateRestoreKept(frag: Node): void {
  for (let n = frag.firstChild; n; ) {
    const next = n.nextSibling;
    const rec = n.nodeType === 8 ? keptByPlaceholder.get(n as Comment) : undefined;
    if (rec && !rec.done) {
      rec.done = true;
      frag.replaceChild(rec.el, n);
      if (exitHook && exitHook.cancel) exitHook.cancel(rec.el);
    }
    n = next;
  }
}

// comment-marker DOM traversal

/**
 * Find the matching end comment marker for a start marker.
 * Searches forward among SIBLINGS ONLY (same parent/depth) for the next
 * <!--k--> comment. Nested markers inside child elements are skipped because
 * they are at a deeper level, not siblings.
 */
function findEndMarker(startMarker: Node): Node | null {
  let node = startMarker.nextSibling;
  while (node) {
    if (node.nodeType === 8 && node.nodeValue === 'k') return node;
    node = node.nextSibling;
  }
  return null;
}

/**
 * Clear all nodes between two markers (exclusive of the markers themselves).
 * @param start - start comment marker
 * @param end - end comment marker (must be a sibling of start)
 */
export function clearNodes(start: Node, end: Node): void {
  const parent = start.parentNode;
  if (!parent) return;
  let node = start.nextSibling;
  while (node && node !== end) {
    const next = node.nextSibling;
    krateRemoveNode(parent, node);
    node = next;
  }
}

/**
 * Insert content into a dynamic region delimited by two <!--k--> comment markers.
 * The start marker is located by the caller (comment-based slot lookup); the
 * end marker is found by searching forward among siblings. Content between the
 * markers is replaced.
 *
 * @param parent - parent node of the dynamic region
 * @param value - new content (string, number, Node, or array)
 * @param startMarker - the opening <!--k--> comment node
 */
export function insert(parent: Node, value: unknown, startMarker: Node): void {
  const endMarker = findEndMarker(startMarker);
  if (endMarker) {
    clearNodes(startMarker, endMarker);
    insertBefore(parent, value, endMarker);
  } else {
    // No end marker found - append at end
    insertBefore(parent, value, null);
  }
}

/** Insert a value (or array of values) before a reference node. */
function insertBefore(parent: Node, value: unknown, before: Node | null): void {
  if (value == null || typeof value === 'boolean') return;
  if (typeof value === 'string' || typeof value === 'number' || typeof value === 'bigint') {
    parent.insertBefore(document.createTextNode(String(value)), before);
  } else if (value instanceof Node) {
    parent.insertBefore(value, before);
  } else if (Array.isArray(value)) {
    for (const item of value) insertBefore(parent, item, before);
  }
}

const ON_RE = /^on[a-z]/i;

// CSS properties (hyphenated, vendor prefix removed) whose numeric values
// take no px unit; mirrors the compiler's htmlspec table (React's
// isUnitlessNumber).
const UNITLESS = /* @__PURE__ */ new Set([
  'animation-iteration-count', 'aspect-ratio', 'border-image-outset', 'border-image-slice',
  'border-image-width', 'box-flex', 'box-flex-group', 'box-ordinal-group', 'column-count',
  'columns', 'flex', 'flex-grow', 'flex-positive', 'flex-shrink', 'flex-negative', 'flex-order',
  'grid-area', 'grid-row', 'grid-row-end', 'grid-row-span', 'grid-row-start', 'grid-column',
  'grid-column-end', 'grid-column-span', 'grid-column-start', 'font-weight', 'line-clamp',
  'line-height', 'opacity', 'order', 'orphans', 'scale', 'tab-size', 'widows', 'z-index', 'zoom',
  'fill-opacity', 'flood-opacity', 'stop-opacity', 'stroke-dasharray', 'stroke-dashoffset',
  'stroke-miterlimit', 'stroke-opacity', 'stroke-width',
]);

function cssName(key: string): string {
  if (key.startsWith('--')) return key;
  const name = key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  return name.startsWith('ms-') ? '-' + name : name;
}

const appliedStyles = /* @__PURE__ */ new WeakMap<Element, Set<string>>();

/**
 * Applies a React style object to el: camelCase keys are hyphenated, numbers
 * get px unless the property is unitless, null/boolean/empty values are
 * skipped, and properties set by the previous object but absent now are
 * removed. Other inline styles are left alone.
 */
export function krateApplyStyle(el: Element, style: Record<string, unknown>): void {
  const decl = (el as HTMLElement).style;
  if (!decl) return;
  const next = new Set<string>();
  for (const key in style) {
    const v = style[key];
    if (v == null || typeof v === 'boolean' || v === '') continue;
    const name = cssName(key);
    const bare = name.replace(/^-(webkit|moz|ms|o)-/, '');
    const text = typeof v === 'number' && v !== 0 && !name.startsWith('--') && !UNITLESS.has(bare) ? v + 'px' : String(v);
    decl.setProperty(name, text);
    next.add(name);
  }
  const prev = appliedStyles.get(el);
  if (prev) {
    for (const name of prev) {
      if (!next.has(name)) decl.removeProperty(name);
    }
  }
  appliedStyles.set(el, next);
}

/**
 * Sets a prop of a custom element the way React 19 does: objects, arrays and
 * functions are properties, as is any value for a property the element
 * already defines. Returns false when the prop is an attribute. An element
 * that is not defined yet gets the property again once it is, so a class
 * accessor is not shadowed by the early own property.
 */
export function krateCustomProp(el: Element, key: string, value: unknown): boolean {
  if (ON_RE.test(key)) {
    krateOn(el, key, value as Parameters<typeof krateOn>[2]);
    return true;
  }
  if (el.localName.indexOf('-') < 1 || key.includes('-')) return false;
  const complex = (typeof value === 'object' && value !== null) || typeof value === 'function';
  if (!complex && !(key in el)) return false;
  (el as unknown as Record<string, unknown>)[key] = value;
  const reg = typeof customElements !== 'undefined' ? customElements : null;
  if (complex && reg && !reg.get(el.localName) && typeof reg.whenDefined === 'function') {
    void reg.whenDefined(el.localName).then(() => {
      const rec = el as unknown as Record<string, unknown>;
      delete rec[key];
      rec[key] = value;
    });
  }
  return true;
}

function setAttr(el: Element, key: string, value: unknown): void {
  if (el.localName.indexOf('-') > 0 && key !== 'class' && key !== 'className' && key !== 'style' && key !== 'ref' && key !== 'key' && key !== 'children') {
    if (krateCustomProp(el, key, value)) return;
  }
  if (key === 'class' || key === 'className') {
    // Guard against false/null/undefined before String() conversion.
    const next = value == null || value === false ? '' : String(value);
    if (el.getAttribute('class') !== next) {
      // className="" renders class="" (as in React); a missing class stays
      // missing.
      if (next === '' && !el.hasAttribute('class') && typeof value !== 'string') return;
      el.setAttribute('class', next);
    }
  } else if (key === 'style') {
    if (typeof value === 'string') {
      if (el.getAttribute('style') !== value) el.setAttribute('style', value);
    } else if (value && typeof value === 'object') {
      krateApplyStyle(el, value as Record<string, unknown>);
    } else if (value == null || value === false) {
      el.removeAttribute('style');
    }
  } else if (ON_RE.test(key)) {
    krateOn(el, key, value as Parameters<typeof krateOn>[2]);
  } else if (key === 'value' || key === 'checked' || key === 'selected' || key === 'defaultValue' || key === 'defaultChecked') {
    // Form-control state is a DOM property, not an attribute: setting the
    // attribute after user interaction has no effect.
    krateSetControl(el, key, value);
  } else if (key === 'ref') {
    // Attached now (the node's children exist and it is about to be
    // inserted) or at the end of a krateRefsBatch, detached when the node is
    // disposed or the rendering effect re-runs. Moving a list row does not
    // dispose it, so its refs stay attached.
    const release = krateAttachRef(el, value as KrateRef, undefined, 'now');
    trackEffect(el, release);
    onCleanup(release);
  } else if (key === 'key' || key === 'children' || key === 'dangerouslySetInnerHTML') {
    // key is reconciliation metadata; children are appended separately.
  } else {
    const name = key === 'htmlFor' ? 'for' : key;
    // aria-* and data-* stringify booleans (aria-selected={false} renders
    // "false"), as in React.
    const stringly = /^(aria|data)-/.test(name);
    // A function (or symbol) is not an attribute value: React drops it rather
    // than writing its source, e.g. a signal getter inside a spread object.
    if (value == null || typeof value === 'function' || typeof value === 'symbol' || (value === false && !stringly)) {
      if (el.hasAttribute(name)) el.removeAttribute(name);
    } else {
      const next = value === true && !stringly ? '' : krateSanitizeAttr(name, String(value));
      if (el.getAttribute(name) !== next) el.setAttribute(name, next);
    }
  }
}

/** A built-in <Link> lowers to these props; plain anchors are left as written. */
function isLinkProps(props: Record<string, unknown>): boolean {
  if ('data-krate-no-base' in props) return false;
  return 'data-krate-link' in props || 'data-krate-external' in props;
}

function linkHref(href: unknown): unknown {
  if (typeof href === 'string') return withBase(href);
  if (typeof href === 'function') return () => linkHref((href as () => unknown)());
  return href;
}

/** Sets a link's URL; the client router, once it is there, marks it when it is active. */
function setLinkHref(el: Element, href: unknown): void {
  setAttr(el, 'href', href);
  (globalThis as { [k: symbol]: { mark?: (el: Element) => void } | undefined })[Symbol.for('krate.router')]?.mark?.(el);
}

// Props applied once the element's children are in place: its ref (React
// attaches refs in the commit) and a select's value (it needs the options).
function isLate(el: Element, key: string): boolean {
  return key === 'ref' || ((key === 'value' || key === 'defaultValue') && el.localName === 'select');
}

const innerOf = /* @__PURE__ */ new WeakMap<Element, string>();

/** Applies props; `late` false skips the late ones (isLate), true applies only those. */
function applyProps(el: Element, props: Record<string, unknown>, late?: boolean, adopting?: boolean): void {
  for (const key in props) {
    if (late !== undefined && isLate(el, key) !== late) continue;
    const link = key === 'href' && isLinkProps(props);
    const value = link ? linkHref(props[key]) : props[key];
    const set = link && 'data-krate-link' in props ? (v: unknown) => setLinkHref(el, v) : (v: unknown) => setAttr(el, key, v);
    if (typeof value === 'function' && (key === 'value' || key === 'checked')) {
      trackEffect(el, krateControl(el, key, value as () => unknown));
    } else if (typeof value === 'function' && !ON_RE.test(key) && key !== 'ref') {
      trackEffect(el, createEffect(() => set((value as () => unknown)())));
    } else {
      set(value);
    }
  }
  if (late) return;
  const html = props.dangerouslySetInnerHTML as { __html?: unknown } | undefined;
  if (html && typeof html === 'object' && html.__html != null) {
    const next = String(html.__html);
    // An adopted element keeps the server's markup, as React's hydration
    // does: the browser serializes parsed HTML differently from the source
    // string, so comparing them would rebuild identical content. One that is
    // rendered again is compared with what it was given before.
    const was = innerOf.get(el);
    if (adopting ? was !== undefined && was !== next : el.innerHTML !== next) el.innerHTML = next;
    innerOf.set(el, next);
  }
}

const spreadKeys = /* @__PURE__ */ new WeakMap<Element, Set<string>>();

/**
 * Applies a spread props object (`<input {...field} />`) to el and re-applies
 * it when the state `get` reads changes: attributes, form state, styles and
 * event handlers are set, and keys the previous object had but the new one
 * lacks are removed.
 */
export function krateSpread(el: Element, get: () => Record<string, unknown> | null | undefined): void {
  trackEffect(
    el,
    createEffect(() => {
      const props = get() || {};
      const next = new Set<string>();
      const prev = spreadKeys.get(el);
      if (prev) {
        for (const key of prev) {
          if (!Object.prototype.propertyIsEnumerable.call(props, key)) setAttr(el, key, undefined);
        }
      }
      for (const key of Object.keys(props)) {
        if (key === 'children' || key === 'key' || key === 'dangerouslySetInnerHTML') continue;
        next.add(key);
        const isLink = key === 'href' && (isLinkProps(props) || (el.hasAttribute('data-krate-link') && !('data-krate-no-base' in props)));
        if (isLink) setLinkHref(el, linkHref(props[key]));
        else setAttr(el, key, props[key]);
      }
      spreadKeys.set(el, next);
    })
  );
}

// Virtual nodes
// While hydration adopts server-rendered list rows, h() returns lightweight
// descriptors instead of DOM nodes (JS evaluates children before parents, so
// the tree must exist before it can be matched against the DOM top-down).

/** A deferred element produced by h() while adopting server-rendered DOM. */
export interface KrateVNode {
  __kv: 1;
  tag: string;
  props: Record<string, unknown> | null;
  children: unknown[];
  /** Effect owner current when h() ran: the component the element belongs to. */
  o?: unknown;
  /** Components this element is the root of; unmounted with the element. */
  u?: unknown[];
}

// Runs fn with the vnode's component as the current effect owner, so the
// effects and components created when the vnode is adopted or materialized
// (later, outside the component's own call) are its children.
function withOwner<T>(owner: unknown, fn: () => T): T {
  if (owner === undefined) return fn();
  const prev = krateSetOwner(owner);
  try {
    return fn();
  } finally {
    krateSetOwner(prev);
  }
}

/** A value that knows how to mount itself or adopt server-rendered DOM. */
export interface KrateAdoptable {
  __ka: 1;
  mount(parent?: Node): Node;
  adopt(cursor: AdoptCursor): void;
  /** Components that returned this value (innermost first), see krateOwn. */
  u?: unknown[];
}

/**
 * Position inside a parent while adopting: `next` is the next unclaimed node.
 * `end`, when set, bounds the adoption: nodes from it on are never claimed
 * (a region delimited by comment markers).
 */
export interface AdoptCursor {
  parent: Node;
  next: Node | null;
  end?: Node | null;
}

let vnodeDepth = 0;

/** Evaluate `fn` with h() producing virtual nodes (see KrateVNode). */
export function withVNodes<T>(fn: () => T): T {
  const saved = vnodeDepth;
  vnodeDepth = saved + 1;
  try {
    return fn();
  } finally {
    vnodeDepth = saved;
  }
}

/** Evaluate `fn` with h() producing real DOM, even inside withVNodes. */
export function withDOM<T>(fn: () => T): T {
  const saved = vnodeDepth;
  vnodeDepth = 0;
  try {
    return fn();
  } finally {
    vnodeDepth = saved;
  }
}

function isVNode(v: unknown): v is KrateVNode {
  return !!v && typeof v === 'object' && (v as KrateVNode).__kv === 1;
}

function isAdoptable(v: unknown): v is KrateAdoptable {
  return !!v && typeof v === 'object' && (v as KrateAdoptable).__ka === 1;
}

const SVG_NS = 'http://www.w3.org/2000/svg';

// Tags that only exist in SVG. Ambiguous names (a, script, style, title) stay
// HTML here and are re-created in the SVG namespace when appended to an SVG
// parent (see adoptSvgChild).
const SVG_TAGS = /* @__PURE__ */ new Set([
  'svg', 'g', 'defs', 'symbol', 'use', 'switch', 'desc', 'metadata', 'path', 'circle', 'ellipse', 'line',
  'polygon', 'polyline', 'rect', 'text', 'tspan', 'textPath', 'image', 'foreignObject', 'marker', 'mask',
  'pattern', 'clipPath', 'linearGradient', 'radialGradient', 'stop', 'filter', 'feBlend', 'feColorMatrix',
  'feComponentTransfer', 'feComposite', 'feConvolveMatrix', 'feDiffuseLighting', 'feDisplacementMap',
  'feDistantLight', 'feDropShadow', 'feFlood', 'feFuncA', 'feFuncB', 'feFuncG', 'feFuncR',
  'feGaussianBlur', 'feImage', 'feMerge', 'feMergeNode', 'feMorphology', 'feOffset', 'fePointLight',
  'feSpecularLighting', 'feSpotLight', 'feTile', 'feTurbulence', 'animate', 'animateMotion',
  'animateTransform', 'set', 'mpath', 'view',
]);

/** Creates an element in the namespace its tag belongs to. */
function createTagElement(tag: string): Element {
  return SVG_TAGS.has(tag) ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
}

/** True when a child appended to parent belongs to the SVG namespace. */
function inSvg(parent: Node): boolean {
  const p = parent as Element;
  return p.namespaceURI === SVG_NS && p.localName !== 'foreignObject';
}

/** Re-creates an HTML-namespace element (a, style, title, ...) as SVG. */
function adoptSvgChild(parent: Node, child: Node): Node {
  const c = child as Element;
  if (c.nodeType !== 1 || c.namespaceURI === SVG_NS || !inSvg(parent)) return child;
  const el = document.createElementNS(SVG_NS, c.localName);
  for (const attr of Array.from(c.attributes)) el.setAttribute(attr.name, attr.value);
  while (c.firstChild) el.appendChild(c.firstChild);
  return el;
}

function buildElement(tag: string, props: Record<string, unknown> | null, children: unknown[]): Element {
  const el = createTagElement(tag);
  if (props) applyProps(el, props, false);
  if (!props || !props.dangerouslySetInnerHTML) {
    for (const child of children) appendChild(el, child);
  }
  if (props) applyProps(el, props, true);
  return el;
}

function materialize(v: KrateVNode): Node {
  const el = withOwner(v.o, () => withDOM(() => buildElement(v.tag, v.props, v.children)));
  trackVNodeOwners(v, el);
  return el;
}

function isTextLike(v: unknown): boolean {
  return v == null || typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' || typeof v === 'bigint';
}

function textOf(v: unknown): string {
  return v == null || typeof v === 'boolean' ? '' : String(v);
}

/** Append any renderable value (node, text, array, reactive function) to parent. */
export function appendChild(parent: Node, child: unknown, context: Node = parent): void {
  if (child == null || typeof child === 'boolean') return;

  if (Array.isArray(child)) {
    for (const c of child) appendChild(parent, c, context);
    return;
  }

  if (typeof child === 'function') {
    createRegion(parent, child as () => unknown, null);
    return;
  }

  if (isVNode(child)) {
    parent.appendChild(adoptSvgChild(context, materialize(child)));
    return;
  }

  if (isAdoptable(child)) {
    parent.appendChild(mountAdoptable(child, context));
    return;
  }

  parent.appendChild(child instanceof Node ? adoptSvgChild(parent, child) : document.createTextNode(String(child)));
}

// Reactive regions
// A function child re-renders when the signals it reads change. A region that
// only ever renders text is a single text node updated in place; once it
// renders nodes it switches to a pair of empty comment markers so it can hold
// any number of nodes (elements, fragments, nested regions and lists).

interface Region {
  text: Text | null;
  start: Comment | null;
  end: Comment | null;
}

/** Move the disposers tracked on one node to another. */
function retrack(from: Node, to: Node): void {
  const arr = (from as Tied)[TIES];
  if (!arr) return;
  (from as Tied)[TIES] = undefined;
  for (const d of arr) trackEffect(to, d);
}

/** Remove (and dispose) every node strictly between start and end. */
export const clearBetween = clearNodes;

function regionToMarkers(r: Region): void {
  if (!r.text) return;
  const t = r.text;
  const p = t.parentNode as Node;
  r.start = document.createComment('');
  r.end = document.createComment('');
  p.insertBefore(r.start, t);
  p.insertBefore(r.end, t.nextSibling);
  retrack(t, r.start);
  p.removeChild(t);
  r.text = null;
}

function updateRegion(r: Region, v: unknown): void {
  if (isTextLike(v)) {
    const s = textOf(v);
    if (r.text) {
      if (r.text.data !== s) r.text.data = s;
      return;
    }
    clearBetween(r.start as Node, r.end as Node);
    if (s !== '') (r.end as Node).parentNode!.insertBefore(document.createTextNode(s), r.end);
    return;
  }
  regionToMarkers(r);
  clearBetween(r.start as Node, r.end as Node);
  const frag = document.createDocumentFragment();
  appendChild(frag, v);
  (r.end as Node).parentNode!.insertBefore(frag, r.end);
}

function mountRegion(fn: () => unknown, init: (r: Region) => void): void {
  const r: Region = { text: null, start: null, end: null };
  let first = true;
  const dispose = createEffect(() => {
    if (!first) {
      updateRegion(r, fn());
      return;
    }
    first = false;
    init(r);
  });
  trackEffect((r.text || r.start) as Node, dispose);
}

function createRegion(parent: Node, fn: () => unknown, before: Node | null): void {
  mountRegion(fn, (r) => {
    const v = fn();
    if (isTextLike(v)) {
      r.text = document.createTextNode(textOf(v));
      parent.insertBefore(r.text, before);
      return;
    }
    r.start = document.createComment('');
    r.end = document.createComment('');
    parent.insertBefore(r.start, before);
    const frag = document.createDocumentFragment();
    appendChild(frag, v);
    parent.insertBefore(frag, before);
    parent.insertBefore(r.end, before);
  });
}

// Adoption (hydration without re-rendering)
// adoptValue walks a rendered value (virtual nodes, text, arrays, regions,
// lists) against the server-rendered DOM at the cursor, binding props and
// effects to the existing nodes. A node that does not match is replaced by a
// freshly built one, so a mismatch degrades to a local client render.

// Markup a build plugin added to the server render sits between
// <!--krate:plugin--> and <!--/krate:plugin-->: it is not part of the
// rendered tree, so adoption passes over it and never removes it.
const PLUGIN_START = 'krate:plugin';
const PLUGIN_END = '/krate:plugin';

/** The node after the plugin range that starts at `start`. */
function afterPluginRange(start: Node, end: Node | null): Node | null {
  let n = start.nextSibling;
  while (n && n !== end && !(n.nodeType === 8 && n.nodeValue === PLUGIN_END)) n = n.nextSibling;
  return n && n !== end ? n.nextSibling : n;
}

function skipComments(c: AdoptCursor): void {
  while (c.next && c.next !== c.end && c.next.nodeType === 8) {
    c.next = c.next.nodeValue === PLUGIN_START ? afterPluginRange(c.next, c.end ?? null) : c.next.nextSibling;
  }
}

/** Insert a node at the cursor (before the next unclaimed node). */
export function insertAt(c: AdoptCursor, node: Node): void {
  const before = c.next && c.next.parentNode === c.parent ? c.next : null;
  if (before !== c.next) c.next = null;
  c.parent.insertBefore(node, before);
}

function claimText(c: AdoptCursor, s: string): Text {
  skipComments(c);
  const n = c.next;
  if (s !== '' && n && n !== c.end && n.nodeType === 3) {
    const t = n as Text;
    if (t.data.length > s.length && t.data.startsWith(s)) t.splitText(s.length);
    else if (t.data !== s) t.data = s;
    c.next = t.nextSibling;
    return t;
  }
  const t = document.createTextNode(s);
  insertAt(c, t);
  return t;
}

/** Remove (and dispose) the nodes from the cursor up to `end` (or the end). */
export function removeRest(c: AdoptCursor, end: Node | null): void {
  let n = c.next;
  while (n && n !== end) {
    if (n.nodeType === 8 && n.nodeValue === PLUGIN_START) {
      n = afterPluginRange(n, end);
      continue;
    }
    const next = n.nextSibling;
    disposeNode(n);
    c.parent.removeChild(n);
    n = next;
  }
  c.next = end;
}

function adoptElement(v: KrateVNode, c: AdoptCursor): void {
  skipComments(c);
  const n = c.next;
  if (n && n !== c.end && n.nodeType === 1 && (n as Element).localName.toLowerCase() === v.tag.toLowerCase()) {
    c.next = n.nextSibling;
    const el = n as Element;
    for (let i = el.attributes.length - 1; i >= 0; i--) {
      const name = el.attributes[i].name;
      if (ON_RE.test(name)) el.removeAttribute(name);
    }
    trackVNodeOwners(v, el);
    withOwner(v.o, () => {
      if (v.props) applyProps(el, v.props, false, true);
      // With scripting enabled the parser leaves noscript content as raw text,
      // and the text of a textarea is the default value the props just set.
      const ownText = v.tag === 'noscript' || (v.tag === 'textarea' && v.children.length === 0);
      if (!ownText && (!v.props || !v.props.dangerouslySetInnerHTML)) {
        const inner: AdoptCursor = { parent: el, next: el.firstChild };
        for (const child of v.children) adoptValue(child, inner);
        removeRest(inner, null);
      }
      if (v.props) applyProps(el, v.props, true);
    });
    return;
  }
  insertAt(c, materialize(v));
}

function adoptRegion(fn: () => unknown, c: AdoptCursor): void {
  mountRegion(fn, (r) => {
    const v = withVNodes(fn);
    if (isTextLike(v)) {
      r.text = claimText(c, textOf(v));
      return;
    }
    r.start = document.createComment('');
    insertAt(c, r.start);
    adoptValue(v, c);
    r.end = document.createComment('');
    insertAt(c, r.end);
  });
}

/** Adopt server-rendered DOM at the cursor for a rendered value. */
export function adoptValue(v: unknown, c: AdoptCursor): void {
  if (v == null || typeof v === 'boolean') return;
  if (Array.isArray(v)) {
    for (const x of v) adoptValue(x, c);
    return;
  }
  if (typeof v === 'function') {
    adoptRegion(v as () => unknown, c);
    return;
  }
  if (isVNode(v)) {
    adoptElement(v, c);
    return;
  }
  if (isAdoptable(v)) {
    adoptAdoptable(v, c);
    return;
  }
  if (v instanceof Node) {
    insertAt(c, v);
    return;
  }
  claimText(c, String(v));
}

export function h(
  tag: string | ((props: Record<string, unknown>) => Node),
  props: Record<string, unknown> | null,
  ...children: unknown[]
): Node {
  if (typeof tag === 'function') {
    // Keep the props object (not a spread copy) so getter props stay live: a
    // list row passes `get item(){...}` accessors that read row signals. Each
    // component call gets an effect owner, so its React effects run
    // children-before-parents and are cleaned up when its nodes are disposed.
    const p = props || {};
    // Absent when there are none, as in React: `props.children || fallback`.
    if (children.length > 0) p.children = children;
    const { value, owner } = krateWithOwner(() => tag(p));
    trackOwner(value, owner);
    return value;
  }

  if (vnodeDepth > 0) {
    return { __kv: 1, tag, props, children, o: krateGetOwner() } as unknown as Node;
  }
  return buildElement(tag, props, children);
}

function getContainer(container: string | HTMLElement): HTMLElement {
  if (typeof container === 'string') {
    const el = document.querySelector(container);
    if (!el) throw new Error(`Container "${container}" not found`);
    return el as HTMLElement;
  }
  return container;
}

export function mount(fn: () => Node, container: string | HTMLElement): void {
  const el = getContainer(container);
  let mounted = false;
  createEffect(() => {
    if (!mounted) {
      mounted = true;
      // A compiled component element (an adoptable) mounts like a child;
      // its refs attach once it is in the document, before onMount runs.
      krateRefsBatch(() => appendChild(el, fn()));
    }
  });
}

export function hydrate(fn: () => Node, container: string | HTMLElement): void {
  const el = getContainer(container);
  if (el.childNodes.length === 0) {
    // Empty container - fall back to mount behavior
    el.appendChild(fn());
    return;
  }
  // SSR content exists - run the component to set up effects/signals.
  // The freshly-built tree is only used to establish reactive subscriptions;
  // it is not attached to the DOM, so dispose its effects to avoid leaks.
  const tree = fn();
  if (tree) disposeNode(tree);
}