// scroll() and scroll progress: one passive listener per container, measured
// in the frame loop's read step. Offsets ("start end", [0, 1], "100px")
// map the scroll position of a target through the container. Ported from
// framer-motion (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { cancelFrame, frame, frameData } from './frameloop.js';
import { defaultOffset } from './generators.js';
import type { AnimationPlaybackControls } from './motion-value.js';
import { interpolate } from './values.js';
import { clamp, noop, progress, velocityPerSecond, warnOnce } from './utils.js';

export interface AxisScrollInfo {
  current: number;
  offset: number[];
  progress: number;
  scrollLength: number;
  targetOffset: number;
  targetLength: number;
  containerLength: number;
  velocity: number;
  interpolate?: (v: number) => number;
  interpolatorOffsets?: number[];
}

export interface ScrollInfo {
  time: number;
  x: AxisScrollInfo;
  y: AxisScrollInfo;
}

export type ScrollOffset = Array<number | string | [number | string, number | string]>;

export interface ScrollInfoOptions {
  container?: Element | null;
  target?: Element | null;
  axis?: 'x' | 'y';
  offset?: ScrollOffset;
}

const createAxisInfo = (): AxisScrollInfo => ({ current: 0, offset: [], progress: 0, scrollLength: 0, targetOffset: 0, targetLength: 0, containerLength: 0, velocity: 0 });
const createScrollInfo = (): ScrollInfo => ({ time: 0, x: createAxisInfo(), y: createAxisInfo() });

const axisKeys = { x: { length: 'Width', position: 'Left' }, y: { length: 'Height', position: 'Top' } } as const;

function updateAxisInfo(el: Element, axisName: 'x' | 'y', info: ScrollInfo, time: number): void {
  const axis = info[axisName];
  const { length, position } = axisKeys[axisName];
  const prev = axis.current;
  const prevTime = info.time;
  axis.current = (el as any)[`scroll${position}`];
  axis.scrollLength = (el as any)[`scroll${length}`] - (el as any)[`client${length}`];
  axis.offset.length = 0;
  axis.offset[0] = 0;
  axis.offset[1] = axis.scrollLength;
  axis.progress = progress(0, axis.scrollLength, axis.current);
  const elapsed = time - prevTime;
  axis.velocity = elapsed > 50 ? 0 : velocityPerSecond(axis.current - prev, elapsed);
}

export const ScrollOffsets = {
  Enter: [
    [0, 1],
    [1, 1],
  ],
  Exit: [
    [0, 0],
    [1, 0],
  ],
  Any: [
    [1, 0],
    [0, 1],
  ],
  All: [
    [0, 0],
    [1, 1],
  ],
} as Record<string, ScrollOffset>;

const namedEdges: Record<string, number> = { start: 0, center: 0.5, end: 1 };

function resolveEdge(edge: number | string, length: number, inset = 0): number {
  let delta = 0;
  if (typeof edge === 'string' && edge in namedEdges) edge = namedEdges[edge];
  if (typeof edge === 'string') {
    const n = parseFloat(edge);
    if (edge.endsWith('px')) delta = n;
    else if (edge.endsWith('%')) edge = n / 100;
    else if (edge.endsWith('vw')) delta = (n / 100) * document.documentElement.clientWidth;
    else if (edge.endsWith('vh')) delta = (n / 100) * document.documentElement.clientHeight;
    else edge = n;
  }
  if (typeof edge === 'number') delta = length * edge;
  return inset + delta;
}

function resolveOffset(offset: any, containerLength: number, targetLength: number, targetInset: number): number {
  let def: any[] = Array.isArray(offset) ? offset : [0, 0];
  if (typeof offset === 'number') def = [offset, offset];
  else if (typeof offset === 'string') {
    offset = offset.trim();
    def = offset.includes(' ') ? offset.split(' ') : [offset, namedEdges[offset] !== undefined ? offset : '0'];
  }
  return resolveEdge(def[0], targetLength, targetInset) - resolveEdge(def[1], containerLength);
}

function calcInset(el: Element, container: Element): { x: number; y: number } {
  const inset = { x: 0, y: 0 };
  let current: Element | null = el;
  while (current && current !== container) {
    if (current instanceof HTMLElement) {
      inset.x += current.offsetLeft;
      inset.y += current.offsetTop;
      current = current.offsetParent;
    } else if (current.tagName === 'svg') {
      const box = current.getBoundingClientRect();
      current = current.parentElement;
      if (!current) break;
      const parentBox = current.getBoundingClientRect();
      inset.x += box.left - parentBox.left;
      inset.y += box.top - parentBox.top;
    } else if (typeof SVGGraphicsElement !== 'undefined' && current instanceof SVGGraphicsElement) {
      const { x, y } = current.getBBox();
      inset.x += x;
      inset.y += y;
      current = current.ownerSVGElement;
    } else {
      break;
    }
  }
  return inset;
}

function resolveOffsets(container: Element, info: ScrollInfo, options: ScrollInfoOptions): void {
  const { offset: def = ScrollOffsets.All, target = container, axis = 'y' } = options;
  const lengthLabel = axis === 'y' ? 'height' : 'width';
  const inset = target !== container ? calcInset(target!, container) : { x: 0, y: 0 };
  const targetSize =
    target === container
      ? { width: container.scrollWidth, height: container.scrollHeight }
      : 'getBBox' in target! && target!.tagName !== 'svg'
        ? (target as SVGGraphicsElement).getBBox()
        : { width: target!.clientWidth, height: target!.clientHeight };
  const containerSize = { width: container.clientWidth, height: container.clientHeight };
  const a = info[axis];
  a.offset.length = 0;
  let changed = !a.interpolate;
  for (let i = 0; i < def.length; i++) {
    const o = resolveOffset(def[i], containerSize[lengthLabel], targetSize[lengthLabel], inset[axis]);
    if (!changed && o !== a.interpolatorOffsets![i]) changed = true;
    a.offset[i] = o;
  }
  if (changed) {
    a.interpolate = interpolate(a.offset, defaultOffset(def), { clamp: false });
    a.interpolatorOffsets = [...a.offset];
  }
  a.progress = clamp(0, 1, a.interpolate!(a.current));
}

function measure(container: Element, target: Element | null | undefined, info: ScrollInfo): void {
  info.x.targetOffset = 0;
  info.y.targetOffset = 0;
  if (target && target !== container) {
    let n: Element | null = target;
    while (n && n !== container) {
      info.x.targetOffset += (n as HTMLElement).offsetLeft || 0;
      info.y.targetOffset += (n as HTMLElement).offsetTop || 0;
      n = (n as HTMLElement).offsetParent;
    }
    warnOnce(getComputedStyle(container).position !== 'static', "Please ensure that the scroll container has a non-static position, like 'relative', so scroll offsets are measured correctly.");
  }
  const t = target || container;
  info.x.targetLength = t === container ? t.scrollWidth : t.clientWidth;
  info.y.targetLength = t === container ? t.scrollHeight : t.clientHeight;
  info.x.containerLength = container.clientWidth;
  info.y.containerLength = container.clientHeight;
}

interface Handler {
  measure(time: number): void;
  notify(): void;
}

const scrollListeners = new WeakMap<Element, () => void>();
const resizeObservers = new WeakMap<Element, ResizeObserver>();
const handlersOf = new WeakMap<Element, Set<Handler>>();
const eventTarget = (el: Element): EventTarget => (el === document.scrollingElement ? window : el);

/** Calls onScroll with scroll position, progress and velocity of both axes on every scroll and resize. */
export function scrollInfo(onScroll: (info: ScrollInfo) => void, { container = typeof document !== 'undefined' ? document.scrollingElement : null, ...options }: ScrollInfoOptions = {}): () => void {
  if (!container) return noop as () => void;
  let handlers = handlersOf.get(container);
  if (!handlers) handlersOf.set(container, (handlers = new Set()));
  const info = createScrollInfo();
  const handler: Handler = {
    measure: (t) => {
      measure(container, options.target, info);
      updateAxisInfo(container, 'x', info, t);
      updateAxisInfo(container, 'y', info, t);
      info.time = t;
      if (options.offset || options.target) resolveOffsets(container, info, options);
    },
    notify: () => onScroll(info),
  };
  handlers.add(handler);
  if (!scrollListeners.has(container)) {
    const set = handlers;
    const notifyAll = (): void => {
      for (const h of set) h.notify();
    };
    const measureAll = (): void => {
      for (const h of set) h.measure(frameData.timestamp);
      frame.preUpdate(notifyAll);
    };
    const listener = (): void => {
      frame.read(measureAll);
    };
    scrollListeners.set(container, listener);
    window.addEventListener('resize', listener, { passive: true });
    if (container !== document.documentElement && typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver(listener);
      ro.observe(container);
      resizeObservers.set(container, ro);
    }
    eventTarget(container).addEventListener('scroll', listener, { passive: true });
    listener();
  }
  const listener = scrollListeners.get(container)!;
  frame.read(listener, false, true);
  return () => {
    cancelFrame(listener);
    const current = handlersOf.get(container);
    if (!current) return;
    current.delete(handler);
    if (current.size) return;
    const l = scrollListeners.get(container);
    scrollListeners.delete(container);
    if (l) {
      eventTarget(container).removeEventListener('scroll', l);
      resizeObservers.get(container)?.disconnect();
      window.removeEventListener('resize', l);
    }
  };
}

export interface ScrollOptions extends ScrollInfoOptions {}

/**
 * Links a function (`(progress, info) => {}`) or an animation's time to scroll
 * progress. Returns the cancel.
 */
export function scroll(onScroll: ((progress: number) => void) | ((progress: number, info: ScrollInfo) => void) | AnimationPlaybackControls, { axis = 'y', container = typeof document !== 'undefined' ? document.scrollingElement : null, ...options }: ScrollOptions = {}): () => void {
  if (!container) return noop as () => void;
  const opts = { axis, container, ...options };
  if (typeof onScroll === 'function') {
    return scrollInfo((info) => (onScroll as (p: number, i: ScrollInfo) => void)(info[axis].progress, info), opts);
  }
  const animation = onScroll;
  if (animation.attachTimeline) {
    return animation.attachTimeline({
      observe: (a: AnimationPlaybackControls) => {
        a.pause();
        return scrollInfo((info) => {
          a.time = (a.iterationDuration ?? a.duration) * info[axis].progress;
        }, opts);
      },
    });
  }
  animation.pause();
  return scrollInfo((info) => {
    animation.time = animation.duration * info[axis].progress;
  }, opts);
}
