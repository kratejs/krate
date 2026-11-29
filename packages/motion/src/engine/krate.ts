// The Krate host. The compiler turns `<motion.div ...>` into a plain `<div>`
// whose server style is the initial state and whose ref is __kmRef(props):
// when the element is in the document the ref creates its MotionNode, links
// it to the nearest motion ancestor in the DOM, and re-applies the props
// whenever a signal they read changes (no re-render, no diff). Removal by a
// conditional or a list asks the runtime's exit hook, which keeps the element
// for its AnimatePresence exit animation.

import { frame } from './frameloop.js';
import { isForcedMotionValue, MotionNode, nodeStore, styleObject, type FeatureDefinition, type PresenceContext } from './node.js';
import { isMotionValue } from './motion-value.js';
import { setStyle } from './render.js';
import { warnOnce } from './utils.js';
import { effect, installExitHook, setRef, untrack } from './runtime.js';
import { batches, configFromScope, createScope, findScope, resolveScope, type Scope, type ScopeKind } from './scope.js';

export type PropsGetter = () => Record<string, any>;

interface Host {
  el: HTMLElement | SVGElement;
  getProps: PropsGetter;
  scope: unknown;
  tag: string;
  features?: Record<string, FeatureDefinition | undefined>;
  strictCheck: boolean;
  node?: MotionNode;
  dispose?: () => void;
  presenceScope?: Scope | null;
  exiting?: ExitRecord;
  unmounted?: boolean;
  waiting?: boolean;
  pendingUnmount?: boolean;
  /** The plain (non motion value) style last written. */
  style?: Record<string, any>;
}

interface ExitRecord {
  el: Element;
  hosts: Host[];
  done: () => void;
  cancelled: boolean;
  group: Scope | null;
  restore?: () => void;
}

const hostOf = new WeakMap<Element, Host>();
let queue: Host[] = [];
let scheduled = false;

function presenceState(scope: Scope): { exiting: Set<ExitRecord>; waiting: Host[]; mounted: boolean } {
  const st = scope.state;
  st.exiting ??= new Set();
  st.waiting ??= [];
  return st as any;
}

function schedule(): void {
  if (scheduled) return;
  scheduled = true;
  queueMicrotask(flush);
}

/** Mounts the queued elements: parents before children, then initial animations children first. */
function flush(): void {
  scheduled = false;
  const hosts = queue.filter((h) => !h.unmounted && h.el.isConnected);
  queue = [];
  if (!hosts.length) return;
  hosts.sort((a, b) => (a.el === b.el ? 0 : a.el.compareDocumentPosition(b.el) & 4 ? -1 : 1));
  const started: Host[] = [];
  for (const h of hosts) if (create(h)) started.push(h);
  for (let i = started.length - 1; i >= 0; i--) start(started[i]);
  batches.current++;
  batches.hydrated = true;
}

function parentNodeOf(el: Element): MotionNode | null {
  for (let p = el.parentElement; p; p = p.parentElement) {
    const n = nodeStore.get(p);
    if (n) return n;
  }
  return null;
}

function presenceFor(h: Host, initial: boolean): PresenceContext | null {
  const scope = h.presenceScope;
  if (!scope) return null;
  const props = scope.get() || {};
  // initial={false} only holds for the children the AnimatePresence renders
  // with itself: elements mounted in the batch that created it.
  const first = scope.batch === batches.current || (scope.batch === 0 && !batches.hydrated);
  return { isPresent: true, initial: initial && first ? props.initial : undefined, custom: props.custom };
}

function create(h: Host): boolean {
  const scope = resolveScope(h.scope);
  h.presenceScope = findScope(scope, 'presence');
  if (h.strictCheck) {
    const lazy = findScope(scope, 'lazy');
    if (lazy && lazy.get().strict) {
      throw new Error('@krate/motion: you have rendered a `motion` component within a `LazyMotion` component with strict mode. Use `m` instead.');
    }
  }
  if (h.presenceScope) {
    const st = presenceState(h.presenceScope);
    const mode = (h.presenceScope.get() || {}).mode;
    if (mode === 'wait' && st.exiting.size) {
      // Enter after the exiting children have left.
      h.waiting = true;
      (h.el as HTMLElement).style.setProperty('display', 'none');
      st.waiting.push(h);
      return false;
    }
  }
  const config = configFromScope(scope);
  bindProps(h, config);
  return true;
}

/** Creates the node on the first run of the props effect, then re-applies props when they change. */
function bindProps(h: Host, config: Record<string, any>): void {
  let first = !h.node;
  let skip = !first;
  h.dispose = effect(() => {
    const props = h.getProps();
    if (skip) {
      // A rebind after a remount: the node already has these props.
      skip = false;
      untrack(() => h.node!.update(props, h.node!.presence));
      return;
    }
    if (first) {
      first = false;
      untrack(() => {
        const presence = presenceFor(h, true);
        const parent = parentNodeOf(h.el);
        const node = new MotionNode({
          parent,
          // Elements mounted together start like a React render: the parent
          // runs the variant animations of its children.
          manuallyAnimateOnMount: !!parent && parent.mountBatch !== batches.current,
          props,
          presence,
          config,
          blockInitialAnimation: presence?.initial === false,
          tag: h.tag,
          features: h.features,
        });
        h.node = node;
        node.mountBatch = batches.current;
        warnMissingFeatures(props, h.features);
        h.style = styleObject(props.style);
        node.mount(h.el);
        node.render();
      });
      return;
    }
    untrack(() => {
      const node = h.node!;
      applyStyle(h, props.style, node);
      node.update(props, node.presence);
      node.updateFeatures();
      void node.animationState.animateChanges();
    });
  });
}

const unitless = new Set(['animationIterationCount', 'aspectRatio', 'columnCount', 'columns', 'flex', 'flexGrow', 'flexShrink', 'fontWeight', 'gridArea', 'gridColumn', 'gridRow', 'lineClamp', 'lineHeight', 'opacity', 'order', 'orphans', 'scale', 'tabSize', 'widows', 'zIndex', 'zoom', 'fillOpacity', 'floodOpacity', 'stopOpacity', 'strokeDasharray', 'strokeDashoffset', 'strokeMiterlimit', 'strokeOpacity', 'strokeWidth']);

/**
 * Writes the plain values of a changed style prop (the compiled style
 * binding ran once, for the first render). Motion values and the values
 * Motion animates are left to the node.
 */
function applyStyle(h: Host, style: unknown, node: MotionNode): void {
  const next = styleObject(style) || {};
  const prev = h.style || {};
  const el = h.el;
  for (const key in next) {
    const v = next[key];
    if (isMotionValue(v) || isForcedMotionValue(key, node.props) || node.hasValue(key) || v === prev[key]) continue;
    if (v == null || v === false || v === '') setStyle(el, key, '');
    else setStyle(el, key, typeof v === 'number' && v !== 0 && !unitless.has(key) && !key.startsWith('--') ? v + 'px' : String(v));
  }
  for (const key in prev) {
    if (next[key] === undefined && !isMotionValue(prev[key]) && !isForcedMotionValue(key, node.props) && !node.hasValue(key)) setStyle(el, key, '');
  }
  h.style = next;
}

const featureProps: Array<[string, string, (p: Record<string, any>) => boolean]> = [
  ['drag', 'drag', (p) => !!(p.drag || p.dragControls || p.onPan || p.onPanStart || p.onPanEnd)],
  ['layout', 'layout', (p) => !!(p.layout || p.layoutId !== undefined)],
  ['hover', 'gesture', (p) => !!(p.whileHover || p.whileTap || p.whileFocus || p.whileInView || p.onHoverStart || p.onTap || p.onViewportEnter)],
];

// The compiler loads a feature for the props it sees on the element; one that
// only arrives through a spread ({...props}) has no feature to run it.
function warnMissingFeatures(props: Record<string, any>, features: Record<string, unknown> | undefined): void {
  for (const [key, name, uses] of featureProps) {
    if (uses(props) && !(features && features[key])) {
      warnOnce(false, `a motion element received ${name} props through a spread, so the compiler did not load the ${name} feature for it. Write one of those props on the element itself.`);
    }
  }
}

function start(h: Host): void {
  const node = h.node;
  if (!node || h.unmounted) return;
  node.updateFeatures();
  void node.animationState.animateChanges();
}

function unmountHost(h: Host): void {
  if (h.unmounted) return;
  h.unmounted = true;
  h.dispose?.();
  h.node?.unmount();
  if (hostOf.get(h.el) === h) hostOf.delete(h.el);
}

/**
 * The ref of a compiled motion element. `getProps` returns its Motion props
 * (reading the signals they depend on); `userRef` is the element's own ref;
 * `scope` the nearest AnimatePresence/MotionConfig/LayoutGroup/LazyMotion;
 * `features` the drag/layout features its props use.
 */
export function __kmRef(
  getProps: PropsGetter,
  userRef?: unknown,
  scope?: unknown,
  tag?: string,
  features?: Array<Record<string, FeatureDefinition>>,
  strict?: boolean,
): (el: Element | null) => (() => void) | void {
  installExitHook(exitHook);
  let merged: Record<string, FeatureDefinition | undefined> | undefined;
  if (features && features.length) {
    merged = {};
    for (const f of features) Object.assign(merged, f);
  }
  return (el) => {
    if (!el) return;
    const prev = hostOf.get(el);
    if (prev && prev.exiting) {
      // Shown again while leaving: the node stays and animates back in.
      cancelExit(prev.exiting);
    }
    if (prev && !prev.unmounted) {
      if (prev.getProps !== getProps && prev.node) {
        // The component was mounted again around the same element (a
        // conditional shown during the exit): read the new instance's props.
        prev.dispose?.();
        prev.getProps = getProps;
        prev.scope = scope;
        bindProps(prev, prev.node.config);
      }
      prev.pendingUnmount = false;
      return detach(prev, setRef(userRef, el));
    }
    const h: Host = { el: el as HTMLElement, getProps, scope, tag: tag || el.localName, features: merged, strictCheck: !!strict };
    hostOf.set(el, h);
    queue.push(h);
    schedule();
    return detach(h, setRef(userRef, el));
  };
}

/** The ref cleanup of a host: release the user's ref, then unmount unless it is leaving. */
function detach(h: Host, releaseUser: () => void): () => void {
  return () => {
    releaseUser();
    if (h.exiting && !h.exiting.cancelled) return;
    if (h.waiting && h.presenceScope) {
      const st = presenceState(h.presenceScope);
      st.waiting = st.waiting.filter((w) => w !== h);
    }
    if (h.presenceScope && h.node && h.el.isConnected) {
      // A component unmounts before its conditional or list removes its
      // element: wait a microtask, so the exit hook can still keep it.
      h.pendingUnmount = true;
      queueMicrotask(() => {
        if (h.pendingUnmount && !h.exiting) unmountHost(h);
        h.pendingUnmount = false;
      });
      return;
    }
    unmountHost(h);
  };
}

/** Creates a provider scope (compiled code calls it at the top of the component that writes the provider). */
export function __kmScope(kind: ScopeKind, get: () => Record<string, any>, parent?: unknown): Scope {
  return createScope(kind, get, parent);
}

function hostsIn(el: Element): Host[] {
  const out: Host[] = [];
  const self = hostOf.get(el);
  if (self) out.push(self);
  const all = el.getElementsByTagName('*');
  for (let i = 0; i < all.length; i++) {
    const h = hostOf.get(all[i]);
    if (h) out.push(h);
  }
  return out;
}

function popLayout(el: HTMLElement): () => void {
  const parent = el.offsetParent as HTMLElement | null;
  const width = el.offsetWidth;
  const height = el.offsetHeight;
  const top = el.offsetTop;
  const left = el.offsetLeft;
  const keys = ['position', 'top', 'left', 'width', 'height'];
  const prev = keys.map((k) => [el.style.getPropertyValue(k), el.style.getPropertyPriority(k)] as const);
  el.style.setProperty('position', 'absolute', 'important');
  el.style.setProperty('top', top + 'px', 'important');
  el.style.setProperty('left', left + 'px', 'important');
  el.style.setProperty('width', width + 'px', 'important');
  el.style.setProperty('height', height + 'px', 'important');
  void parent;
  return () => keys.forEach((k, i) => el.style.setProperty(k, prev[i][0], prev[i][1]));
}

const exitHook = {
  exit(el: Element, done: () => void): boolean {
    const all = hostsIn(el);
    // Already leaving (removed again by a later update): its first exit removes it.
    if (all.some((h) => h.exiting && !h.exiting.cancelled && h.exiting.el === el)) return true;
    const hosts = all.filter((h) => h.node && !h.unmounted && !h.exiting && h.presenceScope);
    if (!hosts.length) return false;
    // The outermost AnimatePresence in the removed subtree runs the exit;
    // nested ones join when they set `propagate`.
    const group = hosts[0].presenceScope!;
    const exiting = hosts.filter((h) => h.presenceScope === group || !!(h.presenceScope!.get() || {}).propagate);
    if (!exiting.length) return false;
    const rec: ExitRecord = { el, hosts: exiting, done, cancelled: false, group };
    const st = presenceState(group);
    st.exiting.add(rec);
    if ((group.get() || {}).mode === 'popLayout' && el instanceof HTMLElement) rec.restore = popLayout(el);
    const custom = (group.get() || {}).custom;
    const animations: Array<Promise<any>> = [];
    for (const h of exiting) {
      h.exiting = rec;
      h.pendingUnmount = false;
      const node = h.node!;
      node.update(node.props, { isPresent: false, custom });
      animations.push(node.animationState.setActive('exit', true));
    }
    void Promise.all(animations).then(() => {
      if (rec.cancelled) return;
      finishExit(rec);
    });
    return true;
  },
  cancel(el: Element): void {
    for (const h of hostsIn(el)) if (h.exiting) cancelExit(h.exiting);
  },
};

function finishExit(rec: ExitRecord): void {
  const st = rec.group ? presenceState(rec.group) : null;
  st?.exiting.delete(rec);
  rec.restore?.();
  rec.done();
  for (const h of rec.hosts) if (!h.unmounted && h.exiting === rec && !h.el.isConnected) unmountHost(h);
  if (st && rec.group && !st.exiting.size) {
    const props = rec.group.get() || {};
    if (props.onExitComplete) frame.postRender(() => props.onExitComplete());
    const waiting = st.waiting.splice(0);
    for (const h of waiting) {
      h.waiting = false;
      (h.el as HTMLElement).style.removeProperty('display');
      if (h.el.isConnected && !h.unmounted) queue.push(h);
    }
    if (waiting.length) schedule();
  }
}

function cancelExit(rec: ExitRecord): void {
  if (rec.cancelled) return;
  rec.cancelled = true;
  rec.restore?.();
  const st = rec.group ? presenceState(rec.group) : null;
  st?.exiting.delete(rec);
  for (const h of rec.hosts) {
    if (h.exiting !== rec) continue;
    h.exiting = undefined;
    const node = h.node;
    if (!node || h.unmounted) continue;
    node.update(node.props, { isPresent: true, custom: node.presence?.custom });
    void node.animationState.setActive('exit', false);
  }
}

/** For tests: mounts queued elements now. */
export function flushMotionMounts(): void {
  flush();
}

export { exitHook as motionExitHook };
