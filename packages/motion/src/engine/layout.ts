// Layout animations. Every element with `layout` or `layoutId` is measured
// before and after each update (Krate: around each signal flush; Preact:
// around each render); when its box changed it is drawn with a transform
// from the old box to the new one and the transform eases to none (FLIP).
// Nested layout elements counter their parents' transform, border-radius and
// box-shadow are corrected for the scale, and an element whose layoutId
// matches one that just left starts from that one's box (shared element
// transitions). Loaded only by elements that use layout props. Follows the
// projection model of framer-motion (MIT, Copyright (c) 2018 Framer B.V.),
// see NOTICE.

import { animateMotionValue, type Transition } from './animation.js';
import { cancelFrame } from './frameloop.js';
import { motionValue, type MotionValue } from './motion-value.js';
import { buildTransform } from './render.js';
import { complex } from './values.js';
import { Feature, scaleCorrectors, type FeatureDefinition, type MotionNode } from './node.js';
import type { Box } from './drag.js';
import { layoutGroupId } from './scope.js';
import { mixNumber } from './utils.js';

export const defaultLayoutTransition: Transition = { duration: 0.45, ease: [0.4, 0, 0.1, 1] };

const mixBox = (a: Box, b: Box, p: number): Box => ({
  x: { min: mixNumber(a.x.min, b.x.min, p), max: mixNumber(a.x.max, b.x.max, p) },
  y: { min: mixNumber(a.y.min, b.y.min, p), max: mixNumber(a.y.max, b.y.max, p) },
});
const copyBox = (b: Box): Box => ({ x: { ...b.x }, y: { ...b.y } });
const len = (a: { min: number; max: number }): number => a.max - a.min;
const center = (a: { min: number; max: number }): number => (a.min + a.max) / 2;
const boxEquals = (a: Box, b: Box): boolean =>
  Math.abs(a.x.min - b.x.min) < 0.5 && Math.abs(a.x.max - b.x.max) < 0.5 && Math.abs(a.y.min - b.y.min) < 0.5 && Math.abs(a.y.max - b.y.max) < 0.5;

/** Maps `box` from an ancestor's visual space back to its layout (local) space. */
function inverseMap(box: Box, from: Box, to: Box): Box {
  const out = copyBox(box);
  for (const axis of ['x', 'y'] as const) {
    const s = len(from[axis]) ? len(to[axis]) / len(from[axis]) : 1;
    out[axis].min = to[axis].min + (box[axis].min - from[axis].min) * s;
    out[axis].max = to[axis].min + (box[axis].max - from[axis].min) * s;
  }
  return out;
}

const projections = new Set<Projection>();
const sharedLeads = new Map<string, Set<Projection>>();
const departed = new Map<string, { box: Box; at: number }>();
let hooksInstalled = false;
let snapshotTaken = false;

function sortedProjections(): Projection[] {
  return Array.from(projections).sort((a, b) => a.node.depth - b.node.depth);
}

/** Measures every layout element's layout box with all layout transforms removed. */
function measureAll(list: Projection[]): Map<Projection, Box> {
  const out = new Map<Projection, Box>();
  const saved: Array<[HTMLElement | SVGElement, string]> = [];
  for (const p of list) {
    const el = p.node.current;
    if (!el || !el.isConnected) continue;
    saved.push([el, el.style.transform]);
    el.style.transform = 'none';
  }
  const sx = typeof window !== 'undefined' ? window.scrollX : 0;
  const sy = typeof window !== 'undefined' ? window.scrollY : 0;
  for (const p of list) {
    const el = p.node.current;
    if (!el || !el.isConnected) continue;
    p.node.notify('BeforeLayoutMeasure');
    const r = el.getBoundingClientRect();
    out.set(p, { x: { min: r.left + sx, max: r.right + sx }, y: { min: r.top + sy, max: r.bottom + sy } });
  }
  for (const [el, t] of saved) el.style.transform = t;
  return out;
}

/** Records where every layout element is drawn, before an update changes the DOM. */
export function layoutWillUpdate(): void {
  if (snapshotTaken || !projections.size) return;
  snapshotTaken = true;
  const list = sortedProjections();
  const idle = list.filter((p) => !p.isAnimating());
  const measured = measureAll(idle);
  for (const p of list) {
    p.snapshot = p.isAnimating() ? p.visualBox() : measured.get(p) || p.layout;
    p.snapshotDependency = p.node.props.layoutDependency;
  }
}

/** Measures every layout element after an update and animates the ones that moved. */
export function layoutDidUpdate(): void {
  if (!snapshotTaken) return;
  snapshotTaken = false;
  const list = sortedProjections();
  const measured = measureAll(list);
  for (const p of list) {
    const box = measured.get(p);
    if (!box) continue;
    p.didUpdate(box);
  }
}

function installHooks(): void {
  if (hooksInstalled) return;
  hooksInstalled = true;
  // In a Preact island the DOM changes while Preact renders its queue.
  const preact = (globalThis as { __krateMotionPreactOptions?: { debounceRendering?: (cb: () => void) => void } }).__krateMotionPreactOptions;
  if (preact) {
    const prev = preact.debounceRendering;
    const defer = (cb: () => void): void => {
      if (prev) prev(cb);
      else void Promise.resolve().then(cb);
    };
    preact.debounceRendering = (cb: () => void) =>
      defer(() => {
        layoutWillUpdate();
        cb();
        layoutDidUpdate();
      });
  }
  if (typeof (globalThis as any).krateOnBeforeFlush === 'function' && typeof (globalThis as any).krateOnAfterFlush === 'function') {
    (globalThis as any).krateOnBeforeFlush(layoutWillUpdate);
    (globalThis as any).krateOnAfterFlush(layoutDidUpdate);
  }
}

/** The layout projection of one node. */
export class Projection {
  layout?: Box;
  snapshot?: Box;
  snapshotDependency: unknown;
  private from?: Box;
  private progress: MotionValue<number> = motionValue(1);
  private target?: Box;
  private localTarget?: Box;
  isAnimationBlocked = false;
  private listeners = new Map<string, Set<(e: any) => void>>();
  private borderRadius?: number;
  private boxShadow?: string;
  private offProgress?: () => void;

  constructor(public node: MotionNode) {}

  get parent(): Projection | null {
    for (let n = this.node.parent; n; n = n.parent) if (n.projection) return n.projection as Projection;
    return null;
  }

  get layoutId(): string | undefined {
    const id = this.node.props.layoutId;
    if (id === undefined || id === null) return undefined;
    const group = layoutGroupId(this.node.layoutScope ?? null);
    return group ? `${group}-${id}` : String(id);
  }

  isAnimating(): boolean {
    return !!this.from && this.progress.get() < 1;
  }

  /** The box the element is drawn in now (page coordinates). */
  visualBox(): Box | undefined {
    if (!this.layout) return undefined;
    if (!this.from || !this.target) return this.layout;
    return mixBox(this.from, this.target, this.progress.get());
  }

  addEventListener(name: string, cb: (e: any) => void): () => void {
    let set = this.listeners.get(name);
    if (!set) this.listeners.set(name, (set = new Set()));
    set.add(cb);
    return () => set!.delete(cb);
  }

  private emit(name: string, e: any): void {
    this.listeners.get(name)?.forEach((cb) => cb(e));
  }

  mount(): void {
    installHooks();
    projections.add(this);
    this.offProgress = this.progress.on('change', () => this.scheduleRenderTree());
    const el = this.node.current;
    if (!el) return;
    const [box] = measureAll([this]).values();
    if (!box) return;
    this.layout = box;
    this.readCorrectedStyles();
    const id = this.layoutId;
    if (id !== undefined) {
      let set = sharedLeads.get(id);
      if (!set) sharedLeads.set(id, (set = new Set()));
      // The element this one takes over from: one still shown (crossfade
      // partner) or one that left in the same update.
      let fromBox: Box | undefined;
      for (const other of set) if (other !== this && other.node.current?.isConnected) fromBox = other.visualBox();
      const gone = departed.get(id);
      if (!fromBox && gone && performance.now() - gone.at < 1000) fromBox = gone.box;
      departed.delete(id);
      set.add(this);
      if (fromBox && !boxEquals(fromBox, box)) this.animateFrom(fromBox, box, true);
    }
    this.node.notify('LayoutMeasure', box, undefined);
  }

  private readCorrectedStyles(): void {
    const el = this.node.current;
    if (!el || typeof getComputedStyle === 'undefined') return;
    const cs = getComputedStyle(el);
    const r = parseFloat(cs.borderTopLeftRadius);
    this.borderRadius = isNaN(r) ? undefined : r;
    this.boxShadow = cs.boxShadow && cs.boxShadow !== 'none' ? cs.boxShadow : undefined;
  }

  unmount(): void {
    projections.delete(this);
    this.offProgress?.();
    this.progress.stop();
    const id = this.layoutId;
    if (id !== undefined) {
      const set = sharedLeads.get(id);
      set?.delete(this);
      const box = this.snapshot && snapshotTaken ? this.snapshot : this.visualBox();
      if (box) departed.set(id, { box, at: performance.now() });
      if (set && !set.size) sharedLeads.delete(id);
    }
  }

  didUpdate(box: Box): void {
    const prev = this.snapshot || this.layout;
    this.snapshot = undefined;
    const { layoutDependency } = this.node.props;
    const dependencyChanged = layoutDependency === undefined || layoutDependency !== this.snapshotDependency;
    const changed = !!prev && !boxEquals(prev, box);
    const delta = prev ? { x: prev.x.min - box.x.min, y: prev.y.min - box.y.min } : { x: 0, y: 0 };
    this.layout = box;
    this.readCorrectedStyles();
    this.node.notify('LayoutMeasure', box, prev);
    this.emit('didUpdate', { delta, hasLayoutChanged: changed, layout: box, snapshot: prev });
    if (!changed || !prev) {
      if (this.from) this.scheduleRenderTree();
      return;
    }
    if (this.isAnimationBlocked || !dependencyChanged) {
      this.from = undefined;
      this.target = box;
      this.scheduleRenderTree();
      return;
    }
    this.animateFrom(prev, box, false);
  }

  private animateFrom(from: Box, to: Box, shared: boolean): void {
    const mode = this.node.props.layout;
    let start = copyBox(from);
    if (!shared && mode === 'position') {
      // Animate the position only: the size changes at once.
      start = { x: { min: from.x.min, max: from.x.min + len(to.x) }, y: { min: from.y.min, max: from.y.min + len(to.y) } };
    } else if (!shared && mode === 'size') {
      start = { x: { min: to.x.min, max: to.x.min + len(from.x) }, y: { min: to.y.min, max: to.y.min + len(from.y) } };
    }
    this.from = start;
    this.target = to;
    const props = this.node.getProps();
    const base: any = props.transition ?? this.node.getDefaultTransition() ?? {};
    const transition: Transition = { ...defaultLayoutTransition, ...(base.layout ?? base) };
    this.progress.jump(0);
    this.node.notify('LayoutAnimationStart');
    if (this.node.shouldReduceMotion) {
      this.progress.set(1);
      this.node.notify('LayoutAnimationComplete');
      return;
    }
    void this.progress.start(animateMotionValue('layout', this.progress, [0, 1], { ...transition, isSync: true } as Transition)).then(() => {
      if (this.progress.get() >= 1) this.node.notify('LayoutAnimationComplete');
    });
    this.scheduleRenderTree();
  }

  private scheduleRenderTree(): void {
    this.node.scheduleRender();
    for (const p of projections) if (p !== this && this.node.current && p.node.current && this.node.current.contains(p.node.current)) p.node.scheduleRender();
  }

  /** The box the element must take in its parent's layout space (counters animating ancestors). */
  private computeLocalTarget(): Box | undefined {
    const v = this.visualBox();
    if (!v) return undefined;
    const chain: Projection[] = [];
    for (let p = this.parent; p; p = p.parent) chain.unshift(p);
    let box = v;
    for (const p of chain) {
      const pv = p.localTarget;
      if (!pv || !p.layout || (!p.from && boxEquals(pv, p.layout))) continue;
      box = inverseMap(box, pv, p.layout);
    }
    return box;
  }

  /** Writes the projection transform and the scale-corrected styles onto the element style. */
  applyProjectionStyles(style: CSSStyleDeclaration, _styleProp?: unknown): void {
    const L = this.layout;
    const V = (this.localTarget = this.computeLocalTarget());
    if (!L || !V) return;
    const sx = len(L.x) ? len(V.x) / len(L.x) : 1;
    const sy = len(L.y) ? len(V.y) / len(L.y) : 1;
    const tx = center(V.x) - center(L.x);
    const ty = center(V.y) - center(L.y);
    const identity = Math.abs(tx) < 0.01 && Math.abs(ty) < 0.01 && Math.abs(sx - 1) < 0.0001 && Math.abs(sy - 1) < 0.0001;
    const user = buildTransform(this.node.latestValues, {}, this.node.props.transformTemplate);
    if (identity) {
      style.transform = user;
      if (this.borderRadius !== undefined && !this.node.latestValues.borderRadius) style.borderRadius = '';
      return;
    }
    const projection = `translate3d(${tx}px, ${ty}px, 0) scale(${sx}, ${sy})`;
    style.transform = user === 'none' ? projection : `${projection} ${user}`;
    style.transformOrigin = '50% 50% 0';
    const radius = this.node.latestValues.borderRadius !== undefined ? parseFloat(this.node.latestValues.borderRadius) : this.borderRadius;
    if (radius !== undefined && !isNaN(radius) && radius > 0) {
      const xr = len(V.x) ? (radius / len(V.x)) * 100 : 0;
      const yr = len(V.y) ? (radius / len(V.y)) * 100 : 0;
      style.borderRadius = `${xr}% / ${yr}%`;
    }
    const shadow = this.node.latestValues.boxShadow ?? this.boxShadow;
    if (shadow && typeof shadow === 'string') {
      const parsed = complex.parse(shadow) as any[];
      if (parsed.length <= 5) {
        const template = complex.createTransformer!(shadow);
        const o = typeof parsed[0] !== 'number' ? 1 : 0;
        parsed[o] /= sx;
        parsed[o + 1] /= sy;
        const avg = mixNumber(sx, sy, 0.5);
        if (typeof parsed[o + 2] === 'number') parsed[o + 2] /= avg;
        if (typeof parsed[o + 3] === 'number') parsed[o + 3] /= avg;
        style.boxShadow = template(parsed);
      }
    }
  }
}

class LayoutFeature extends Feature {
  mount(): void {
    const node = this.node;
    if (!node.projection) node.projection = new Projection(node);
    const p = node.projection as Projection;
    p.mount();
    const { layoutDependency } = node.props;
    p.snapshotDependency = layoutDependency;
  }
  update(): void {}
  unmount(): void {
    const p = this.node.projection as Projection | undefined;
    p?.unmount();
    cancelFrame(this.node.render);
  }
}

scaleCorrectors.borderRadius = { correct: (v: any) => v };
scaleCorrectors.boxShadow = { correct: (v: any) => v };

/** The layout feature (`layout`, `layoutId`). */
export const layoutFeatures: Record<string, FeatureDefinition> = {
  layout: { isEnabled: (p) => !!(p.layout || p.layoutId !== undefined), Feature: LayoutFeature },
};
