// Pan and drag. A PanSession follows one pointer from pointerdown (offset,
// delta, velocity per frame); drag moves the node's x/y motion values, with
// constraints (an object or a ref to a containing element), elastic edges,
// direction lock, a momentum (inertia) animation on release and drag
// controls. Loaded only by elements that use drag or pan props. Ported from
// framer-motion (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { animateMotionValue } from './animation.js';
import { cancelFrame, frame, frameData, time } from './frameloop.js';
import { addDomEvent, addPointerEvent, extractEventInfo, isPrimaryPointer, setDragLock, type EventInfo } from './gestures.js';
import type { MotionValue } from './motion-value.js';
import { Feature, type FeatureDefinition, type MotionNode } from './node.js';
import { percent } from './values.js';
import { clamp, millisecondsToSeconds, mixNumber, noop, progress, secondsToMilliseconds } from './utils.js';

export interface Point {
  x: number;
  y: number;
}

export interface PanInfo {
  point: Point;
  delta: Point;
  offset: Point;
  velocity: Point;
}

interface TimestampedPoint extends Point {
  timestamp: number;
}

interface PanHandlers {
  onSessionStart?: (e: PointerEvent, info: PanInfo) => void;
  onStart?: (e: PointerEvent, info: PanInfo) => void;
  onMove?: (e: PointerEvent, info: PanInfo) => void;
  onEnd?: (e: PointerEvent, info: PanInfo) => void;
  onSessionEnd?: (e: PointerEvent, info: PanInfo) => void;
  resumeAnimation?: () => void;
}

const sub = (a: Point, b: Point): Point => ({ x: a.x - b.x, y: a.y - b.y });

function getVelocity(history: TimestampedPoint[], timeDelta: number): Point {
  if (history.length < 2) return { x: 0, y: 0 };
  let i = history.length - 1;
  let p: TimestampedPoint | null = null;
  const last = history[history.length - 1];
  while (i >= 0) {
    p = history[i];
    if (last.timestamp - p.timestamp > secondsToMilliseconds(timeDelta)) break;
    i--;
  }
  if (!p) return { x: 0, y: 0 };
  const t = millisecondsToSeconds(last.timestamp - p.timestamp);
  if (t === 0) return { x: 0, y: 0 };
  const v = { x: (last.x - p.x) / t, y: (last.y - p.y) / t };
  if (v.x === Infinity) v.x = 0;
  if (v.y === Infinity) v.y = 0;
  return v;
}

function getPanInfo({ point }: EventInfo, history: TimestampedPoint[]): PanInfo {
  return { point, delta: sub(point, history[history.length - 1]), offset: sub(point, history[0]), velocity: getVelocity(history, 0.1) };
}

/** Tracks one pointer gesture until release. */
export class PanSession {
  private startEvent: PointerEvent | null = null;
  private lastMoveEvent: PointerEvent | null = null;
  private lastMoveEventInfo: EventInfo | null = null;
  private pendingMove = false;
  private history: TimestampedPoint[] = [];
  private handlers: PanHandlers = {};
  private removeListeners?: () => void;
  private transformPagePoint?: (p: Point) => Point;
  private distanceThreshold = 3;
  private dragSnapToOrigin = false;

  constructor(event: PointerEvent, handlers: PanHandlers, { transformPagePoint, dragSnapToOrigin = false, distanceThreshold = 3 }: { transformPagePoint?: (p: Point) => Point; dragSnapToOrigin?: boolean; distanceThreshold?: number } = {}) {
    if (!isPrimaryPointer(event)) return;
    this.dragSnapToOrigin = dragSnapToOrigin;
    this.handlers = handlers;
    this.transformPagePoint = transformPagePoint;
    this.distanceThreshold = distanceThreshold;
    const initial = this.transform(extractEventInfo(event));
    this.history = [{ ...initial.point, timestamp: frameData.timestamp }];
    handlers.onSessionStart?.(event, getPanInfo(initial, this.history));
    const offMove = addPointerEvent(window, 'pointermove', this.handlePointerMove);
    const offUp = addPointerEvent(window, 'pointerup', this.handlePointerUp);
    const offCancel = addPointerEvent(window, 'pointercancel', this.handlePointerUp);
    this.removeListeners = () => {
      offMove();
      offUp();
      offCancel();
    };
  }

  private transform(info: EventInfo): EventInfo {
    return this.transformPagePoint ? { point: this.transformPagePoint(info.point) } : info;
  }

  private updatePoint = (): void => {
    this.applyPoint(frameData.timestamp);
  };

  private applyPoint(timestamp: number): void {
    this.pendingMove = false;
    if (!(this.lastMoveEvent && this.lastMoveEventInfo)) return;
    const info = getPanInfo(this.lastMoveEventInfo, this.history);
    const started = this.startEvent !== null;
    if (!started && Math.hypot(info.offset.x, info.offset.y) < this.distanceThreshold) return;
    this.history.push({ ...info.point, timestamp });
    const { onStart, onMove } = this.handlers;
    if (!started) {
      onStart?.(this.lastMoveEvent, info);
      this.startEvent = this.lastMoveEvent;
    }
    onMove?.(this.lastMoveEvent, info);
  }

  private handlePointerMove = (event: PointerEvent, info: EventInfo): void => {
    this.lastMoveEvent = event;
    this.lastMoveEventInfo = this.transform(info);
    this.pendingMove = true;
    frame.update(this.updatePoint, true);
  };

  private handlePointerUp = (event: PointerEvent, info: EventInfo): void => {
    // A move whose frame has not run yet is applied now: a quick drag, or a
    // browser that runs no frame between the moves and the release (WebKit
    // under a burst of input), would otherwise end where the last frame was,
    // or not move at all.
    if (this.pendingMove) {
      cancelFrame(this.updatePoint);
      this.applyPoint(time.now());
    }
    this.end();
    const { onEnd, onSessionEnd, resumeAnimation } = this.handlers;
    if (this.dragSnapToOrigin) resumeAnimation?.();
    if (!(this.lastMoveEvent && this.lastMoveEventInfo)) return;
    const panInfo = getPanInfo(event.type === 'pointercancel' ? this.lastMoveEventInfo : this.transform(info), this.history);
    if (this.startEvent && onEnd) onEnd(event, panInfo);
    onSessionEnd?.(event, panInfo);
  };

  updateHandlers(handlers: PanHandlers): void {
    this.handlers = handlers;
  }

  end(): void {
    this.removeListeners?.();
    cancelFrame(this.updatePoint);
  }
}

const asyncHandler = (handler?: (e: PointerEvent, info: PanInfo) => void) => (e: PointerEvent, info: PanInfo) => {
  if (handler) frame.postRender(() => handler(e, info));
};

class PanGesture extends Feature {
  private session?: PanSession;
  private removeListener: () => void = noop as () => void;
  private handlers(): PanHandlers {
    const { onPanSessionStart, onPanStart, onPan, onPanEnd } = this.node.getProps();
    return {
      onSessionStart: asyncHandler(onPanSessionStart),
      onStart: asyncHandler(onPanStart),
      onMove: onPan,
      onEnd: (e, info) => {
        delete this.session;
        if (onPanEnd) frame.postRender(() => onPanEnd(e, info));
      },
    };
  }
  mount(): void {
    this.removeListener = addPointerEvent(this.node.current!, 'pointerdown', (e) => {
      this.session = new PanSession(e, this.handlers(), { transformPagePoint: this.node.getTransformPagePoint() });
    });
  }
  update(): void {
    this.session?.updateHandlers(this.handlers());
  }
  unmount(): void {
    this.removeListener();
    this.session?.end();
  }
}

// Boxes

export interface Axis {
  min: number;
  max: number;
}

export interface Box {
  x: Axis;
  y: Axis;
}

const calcLength = (a: Axis): number => a.max - a.min;

/** The element's box in page coordinates, measured without its own transform. */
export function measureLayoutBox(el: HTMLElement | SVGElement): Box {
  const prev = el.style.transform;
  el.style.transform = 'none';
  const r = el.getBoundingClientRect();
  el.style.transform = prev;
  const sx = typeof window !== 'undefined' ? window.scrollX : 0;
  const sy = typeof window !== 'undefined' ? window.scrollY : 0;
  return { x: { min: r.left + sx, max: r.right + sx }, y: { min: r.top + sy, max: r.bottom + sy } };
}

export function measurePageBox(el: Element): Box {
  const r = el.getBoundingClientRect();
  const sx = typeof window !== 'undefined' ? window.scrollX : 0;
  const sy = typeof window !== 'undefined' ? window.scrollY : 0;
  return { x: { min: r.left + sx, max: r.right + sx }, y: { min: r.top + sy, max: r.bottom + sy } };
}

// Constraints

export interface Constraint {
  min?: number;
  max?: number;
}

export function applyConstraints(point: number, { min, max }: Constraint, elastic?: Axis): number {
  if (min !== undefined && point < min) point = elastic ? mixNumber(min, point, elastic.min) : Math.max(point, min);
  else if (max !== undefined && point > max) point = elastic ? mixNumber(max, point, elastic.max) : Math.min(point, max);
  return point;
}

export function calcViewportAxisConstraints(layout: Axis, constraints: Axis): Constraint {
  let min = constraints.min - layout.min;
  let max = constraints.max - layout.max;
  if (constraints.max - constraints.min < layout.max - layout.min) [min, max] = [max, min];
  return { min, max };
}

export function calcOrigin(source: Axis, target: Axis): number {
  let origin = 0.5;
  const s = calcLength(source);
  const t = calcLength(target);
  if (t > s) origin = progress(target.min, target.max - s, source.min);
  else if (s > t) origin = progress(source.min, source.max - t, target.min);
  return clamp(0, 1, origin);
}

export const defaultElastic = 0.35;

export function resolveDragElastic(elastic: number | boolean | Partial<Record<'top' | 'left' | 'right' | 'bottom', number>> = defaultElastic): { x: Axis; y: Axis } {
  if (elastic === false) elastic = 0;
  else if (elastic === true) elastic = defaultElastic;
  const point = (label: string): number => (typeof elastic === 'number' ? elastic : (elastic as Record<string, number>)[label] || 0);
  return { x: { min: point('left'), max: point('right') }, y: { min: point('top'), max: point('bottom') } };
}

const isRefObject = (v: unknown): v is { current: Element | null } => typeof v === 'object' && v !== null && Object.prototype.hasOwnProperty.call(v, 'current');

function shouldDrag(axis: 'x' | 'y', drag: unknown, current: 'x' | 'y' | null): boolean {
  return (drag === true || drag === axis) && (current === null || current === axis);
}

function getCurrentDirection(offset: Point, threshold = 10): 'x' | 'y' | null {
  if (Math.abs(offset.y) > threshold) return 'y';
  if (Math.abs(offset.x) > threshold) return 'x';
  return null;
}

const axes: Array<'x' | 'y'> = ['x', 'y'];

/** The drag of one node; also what DragControls start. */
export class NodeDragControls {
  private openDragLock: (() => void) | null = null;
  isDragging = false;
  private currentDirection: 'x' | 'y' | null = null;
  private originPoint: Point = { x: 0, y: 0 };
  private constraints: false | { x: Constraint; y: Constraint } = false;
  private hasMutatedConstraints = false;
  private elastic = resolveDragElastic();
  private panSession?: PanSession;
  private latestEvent: PointerEvent | null = null;
  private latestInfo: PanInfo | null = null;
  layoutBox?: Box;

  constructor(public node: MotionNode) {}

  getProps(): Record<string, any> {
    const p = this.node.getProps();
    return {
      ...p,
      drag: p.drag ?? false,
      dragDirectionLock: p.dragDirectionLock ?? false,
      dragPropagation: p.dragPropagation ?? false,
      dragConstraints: p.dragConstraints ?? false,
      dragElastic: p.dragElastic ?? defaultElastic,
      dragMomentum: p.dragMomentum ?? true,
    };
  }

  getAxisMotionValue(axis: 'x' | 'y'): MotionValue {
    const props = this.node.getProps();
    const external = props[`_drag${axis.toUpperCase()}`];
    return external || this.node.getValue(axis, (props.initial && typeof props.initial === 'object' ? props.initial[axis] : undefined) || 0)!;
  }

  start(originEvent: PointerEvent, { snapToCursor = false, distanceThreshold }: { snapToCursor?: boolean; distanceThreshold?: number } = {}): void {
    if (this.node.presence && this.node.presence.isPresent === false) return;
    const onSessionStart = (e: PointerEvent): void => {
      if (this.getProps().dragSnapToOrigin) this.pauseAnimation();
      else this.stopAnimation();
      if (snapToCursor) this.snapToCursor(extractEventInfo(e).point);
    };
    const onStart = (e: PointerEvent, info: PanInfo): void => {
      const { drag, dragPropagation, onDragStart } = this.getProps();
      if (drag && !dragPropagation) {
        this.openDragLock?.();
        this.openDragLock = setDragLock(drag);
        if (!this.openDragLock) return;
      }
      this.latestEvent = e;
      this.latestInfo = info;
      this.isDragging = true;
      this.currentDirection = null;
      this.resolveConstraints();
      if (this.node.projection) this.node.projection.isAnimationBlocked = true;
      for (const axis of axes) {
        let current: any = this.getAxisMotionValue(axis).get() || 0;
        if (percent.test(current) && this.layoutBox) current = calcLength(this.layoutBox[axis]) * (parseFloat(current) / 100);
        this.originPoint[axis] = current;
      }
      if (onDragStart) frame.postRender(() => onDragStart(e, info));
      void this.node.animationState?.setActive('whileDrag', true);
    };
    const onMove = (e: PointerEvent, info: PanInfo): void => {
      this.latestEvent = e;
      this.latestInfo = info;
      const { dragPropagation, dragDirectionLock, onDirectionLock, onDrag } = this.getProps();
      if (!dragPropagation && !this.openDragLock) return;
      const { offset } = info;
      if (dragDirectionLock && this.currentDirection === null) {
        this.currentDirection = getCurrentDirection(offset);
        if (this.currentDirection !== null && onDirectionLock) onDirectionLock(this.currentDirection);
        return;
      }
      this.updateAxis('x', offset);
      this.updateAxis('y', offset);
      this.node.render();
      if (onDrag) onDrag(e, info);
    };
    const onSessionEnd = (e: PointerEvent, info: PanInfo): void => {
      this.latestEvent = e;
      this.latestInfo = info;
      this.stop(e, info);
      this.latestEvent = null;
      this.latestInfo = null;
    };
    const resumeAnimation = (): void => {
      for (const axis of axes) {
        const mv = this.getAxisMotionValue(axis);
        if (mv.animation?.state === 'paused') mv.animation.play();
      }
    };
    this.panSession = new PanSession(
      originEvent,
      { onSessionStart, onStart, onMove, onSessionEnd, resumeAnimation },
      { transformPagePoint: this.node.getTransformPagePoint(), dragSnapToOrigin: this.getProps().dragSnapToOrigin, distanceThreshold },
    );
  }

  stop(event?: PointerEvent, panInfo?: PanInfo): void {
    const e = event || this.latestEvent;
    const info = panInfo || this.latestInfo;
    const wasDragging = this.isDragging;
    this.cancel();
    if (!wasDragging || !info || !e) return;
    void this.startAnimation(info.velocity);
    const { onDragEnd } = this.getProps();
    if (onDragEnd) frame.postRender(() => onDragEnd(e, info));
  }

  cancel(): void {
    this.isDragging = false;
    if (this.node.projection) this.node.projection.isAnimationBlocked = false;
    this.panSession?.end();
    this.panSession = undefined;
    if (!this.getProps().dragPropagation && this.openDragLock) {
      this.openDragLock();
      this.openDragLock = null;
    }
    void this.node.animationState?.setActive('whileDrag', false);
  }

  private updateAxis(axis: 'x' | 'y', offset: Point): void {
    const { drag } = this.getProps();
    if (!offset || !shouldDrag(axis, drag, this.currentDirection)) return;
    let next = this.originPoint[axis] + offset[axis];
    if (this.constraints && this.constraints[axis]) next = applyConstraints(next, this.constraints[axis], this.elastic[axis]);
    this.getAxisMotionValue(axis).set(next);
  }

  private resolveConstraints(): void {
    const { dragConstraints, dragElastic } = this.getProps();
    if (dragConstraints && isRefObject(dragConstraints)) {
      this.constraints = this.resolveRefConstraints();
    } else if (dragConstraints && typeof dragConstraints === 'object') {
      const { top, left, bottom, right } = dragConstraints as Record<string, number | undefined>;
      this.constraints = { x: { min: left, max: right }, y: { min: top, max: bottom } };
    } else {
      this.constraints = false;
    }
    this.elastic = resolveDragElastic(dragElastic);
  }

  /** Constraints from a containing element: how far the box can move and stay inside it. */
  private resolveRefConstraints(): false | { x: Constraint; y: Constraint } {
    const { dragConstraints, onMeasureDragConstraints } = this.getProps();
    const el = dragConstraints && dragConstraints.current;
    if (!el || !this.node.current) return false;
    const offset = { x: Number(this.getAxisMotionValue('x').get()) || 0, y: Number(this.getAxisMotionValue('y').get()) || 0 };
    const visual = measurePageBox(this.node.current);
    // The layout box is where the element is with its drag offset removed.
    const layout: Box = { x: { min: visual.x.min - offset.x, max: visual.x.max - offset.x }, y: { min: visual.y.min - offset.y, max: visual.y.max - offset.y } };
    this.layoutBox = layout;
    const box = measurePageBox(el);
    let measured = { x: calcViewportAxisConstraints(layout.x, box.x), y: calcViewportAxisConstraints(layout.y, box.y) };
    if (onMeasureDragConstraints) {
      const user = onMeasureDragConstraints({ top: measured.y.min, left: measured.x.min, bottom: measured.y.max, right: measured.x.max });
      this.hasMutatedConstraints = !!user;
      if (user) measured = { x: { min: user.left, max: user.right }, y: { min: user.top, max: user.bottom } };
    }
    return measured as { x: Constraint; y: Constraint };
  }

  private startAnimation(velocity: Point): Promise<void> {
    const { drag, dragMomentum, dragElastic, dragTransition, dragSnapToOrigin, onDragTransitionEnd } = this.getProps();
    const constraints: any = this.constraints || {};
    const animations = axes.map((axis) => {
      if (!shouldDrag(axis, drag, this.currentDirection)) return undefined;
      let transition = (constraints && constraints[axis]) || {};
      if (dragSnapToOrigin) transition = { min: 0, max: 0 };
      const inertiaTransition = {
        type: 'inertia',
        velocity: dragMomentum ? velocity[axis] : 0,
        bounceStiffness: dragElastic ? 200 : 1000000,
        bounceDamping: dragElastic ? 40 : 10000000,
        timeConstant: 750,
        restDelta: 1,
        restSpeed: 10,
        ...dragTransition,
        ...transition,
      };
      const mv = this.getAxisMotionValue(axis);
      return mv.start(animateMotionValue(axis, mv, 0, inertiaTransition as any, this.node));
    });
    return Promise.all(animations).then(() => onDragTransitionEnd?.());
  }

  private stopAnimation(): void {
    for (const axis of axes) this.getAxisMotionValue(axis).stop();
  }

  private pauseAnimation(): void {
    for (const axis of axes) this.getAxisMotionValue(axis).animation?.pause();
  }

  private snapToCursor(point: Point): void {
    const { drag } = this.getProps();
    if (!this.node.current) return;
    const box = measureLayoutBox(this.node.current);
    for (const axis of axes) {
      if (!shouldDrag(axis, drag, this.currentDirection)) continue;
      this.getAxisMotionValue(axis).set(point[axis] - mixNumber(box[axis].min, box[axis].max, 0.5));
    }
  }

  /** On resize, keeps the element at the same relative place inside ref constraints. */
  private scalePositionWithinConstraints(): void {
    const { drag, dragConstraints } = this.getProps();
    if (!isRefObject(dragConstraints) || !this.constraints || !this.node.current) return;
    this.stopAnimation();
    const boxProgress = { x: 0, y: 0 };
    for (const axis of axes) {
      const latest = Number(this.getAxisMotionValue(axis).get()) || 0;
      boxProgress[axis] = calcOrigin({ min: latest, max: latest }, this.constraints[axis] as Axis);
    }
    this.resolveConstraints();
    if (!this.constraints) return;
    for (const axis of axes) {
      if (!shouldDrag(axis, drag, null)) continue;
      const { min = 0, max = 0 } = this.constraints[axis];
      this.getAxisMotionValue(axis).set(mixNumber(min, max, boxProgress[axis]));
    }
  }

  addListeners(): () => void {
    const el = this.node.current;
    if (!el) return noop as () => void;
    const offDown = addPointerEvent(el, 'pointerdown', (e) => {
      const { drag, dragListener = true } = this.getProps();
      if (drag && dragListener) this.start(e);
    });
    const offResize = addDomEvent(window, 'resize', () => this.scalePositionWithinConstraints());
    let offLayout: (() => void) | undefined;
    frame.read(() => {
      const { dragConstraints } = this.getProps();
      if (isRefObject(dragConstraints) && dragConstraints.current) this.constraints = this.resolveRefConstraints();
      // While dragging, a layout change (a Reorder list moving this item)
      // must not move the element under the pointer.
      const projection = this.node.projection;
      if (projection && projection.addEventListener) {
        offLayout = projection.addEventListener('didUpdate', ({ delta, hasLayoutChanged }: { delta: Point; hasLayoutChanged: boolean }) => {
          if (!this.isDragging || !hasLayoutChanged) return;
          for (const axis of axes) {
            const mv = this.getAxisMotionValue(axis);
            this.originPoint[axis] += delta[axis];
            mv.set((Number(mv.get()) || 0) + delta[axis]);
          }
          this.node.render();
        });
      }
    });
    return () => {
      offDown();
      offResize();
      offLayout?.();
    };
  }
}

/** Starts drags of the elements it is passed to (`dragControls`) from another element's pointerdown. */
export class DragControls {
  private componentControls = new Set<NodeDragControls>();
  subscribe(controls: NodeDragControls): () => void {
    this.componentControls.add(controls);
    return () => this.componentControls.delete(controls);
  }
  start(event: PointerEvent | { nativeEvent: PointerEvent }, options?: { snapToCursor?: boolean; distanceThreshold?: number }): void {
    const e = (event as { nativeEvent?: PointerEvent }).nativeEvent || (event as PointerEvent);
    this.componentControls.forEach((c) => c.start(e, options));
  }
  cancel(): void {
    this.componentControls.forEach((c) => c.cancel());
  }
  stop(): void {
    this.componentControls.forEach((c) => c.stop());
  }
}

export const createDragControls = (): DragControls => new DragControls();

class DragGesture extends Feature {
  controls: NodeDragControls;
  private removeGroupControls: () => void = noop as () => void;
  private removeListeners: () => void = noop as () => void;
  constructor(node: MotionNode) {
    super(node);
    this.controls = new NodeDragControls(node);
  }
  mount(): void {
    const { dragControls } = this.node.getProps();
    if (dragControls) this.removeGroupControls = dragControls.subscribe(this.controls);
    this.removeListeners = this.controls.addListeners();
    const el = this.node.current as HTMLElement | null;
    const { drag, dragListener } = this.node.getProps();
    if (el && drag && dragListener !== false) {
      el.draggable = false;
      el.style.userSelect = 'none';
      (el.style as any).webkitUserSelect = 'none';
      el.style.touchAction = drag === true ? 'none' : `pan-${drag === 'x' ? 'y' : 'x'}`;
    }
  }
  unmount(): void {
    this.removeGroupControls();
    this.removeListeners();
  }
}

/** The drag and pan features (`drag`, `onPan*`). */
export const dragFeatures: Record<string, FeatureDefinition> = {
  pan: { isEnabled: (p) => !!(p.onPan || p.onPanStart || p.onPanEnd || p.onPanSessionStart), Feature: PanGesture },
  drag: { isEnabled: (p) => !!p.drag || !!p.dragControls, Feature: DragGesture },
};
