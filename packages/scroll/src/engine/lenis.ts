// The smooth scroll engine: a Lenis 1.3 compatible class. It keeps the page
// (or a wrapper element) on native scroll and animates scrollTop/scrollLeft
// itself from wheel and touch input, so position: sticky, IntersectionObserver
// and scroll-linked animations keep working. The algorithm follows Lenis
// (MIT, darkroom.engineering); see NOTICE.

import { registerPageScroller, unregisterPageScroller } from './router.js';

export const version = '1.3.29';

export type EasingFunction = (time: number) => number;
export type OnUpdateCallback = (value: number, completed: boolean) => void;
export type OnStartCallback = () => void;
export type UserData = Record<string, unknown>;
export type Scrolling = boolean | 'native' | 'smooth';
export type LenisEvent = 'scroll' | 'virtual-scroll';
export type ScrollCallback = (lenis: Lenis) => void;
export type VirtualScrollData = {
  deltaX: number;
  deltaY: number;
  event: WheelEvent | TouchEvent;
};
export type VirtualScrollCallback = (data: VirtualScrollData) => void;
export type Orientation = 'vertical' | 'horizontal';
export type GestureOrientation = 'vertical' | 'horizontal' | 'both';

export type FromToOptions = {
  lerp?: number;
  duration?: number;
  easing?: EasingFunction;
  onStart?: OnStartCallback;
  onUpdate?: OnUpdateCallback;
};

export type ScrollToOptions = {
  /** Added to the target value. @default 0 */
  offset?: number;
  /** Jump to the target without animating. @default false */
  immediate?: boolean;
  /** Ignore user input until the scroll has finished. @default false */
  lock?: boolean;
  /** Animation duration in seconds. */
  duration?: number;
  /** Easing of a duration-based animation. */
  easing?: EasingFunction;
  /** Linear interpolation intensity (0 to 1). */
  lerp?: number;
  onStart?: (lenis: Lenis) => void;
  onComplete?: (lenis: Lenis) => void;
  /** Scroll even while stopped or locked. @default false */
  force?: boolean;
  /** The scroll comes from code rather than user input. @default true */
  programmatic?: boolean;
  /** Passed through the scroll events of this scroll. */
  userData?: UserData;
};

export type LenisOptions = {
  /** The scroll container. @default window */
  wrapper?: Window | HTMLElement | Element;
  /** The scrolled content, usually the wrapper's child. @default document.documentElement */
  content?: HTMLElement | Element;
  /** Where wheel and touch events are listened to. @default wrapper */
  eventsTarget?: Window | HTMLElement | Element;
  /** Smooth wheel scrolling. @default true */
  smoothWheel?: boolean;
  /** Smooth touch scrolling (mimics native inertia). @default false */
  syncTouch?: boolean;
  /** lerp of the touch inertia. @default 0.075 */
  syncTouchLerp?: number;
  /** Strength of the syncTouch inertia. @default 1.7 */
  touchInertiaExponent?: number;
  /** Duration in seconds; set it (or easing) to animate by duration instead of lerp. */
  duration?: number;
  /** @default (t) => Math.min(1, 1.001 - Math.pow(2, -10 * t)) */
  easing?: EasingFunction;
  /** Linear interpolation intensity (0 to 1). @default 0.1 */
  lerp?: number;
  /** Infinite scrolling. @default false */
  infinite?: boolean;
  /** @default 'vertical' */
  orientation?: Orientation;
  /** @default 'vertical' ('both' when orientation is horizontal) */
  gestureOrientation?: GestureOrientation;
  /** @default 1 */
  touchMultiplier?: number;
  /** @default 1 */
  wheelMultiplier?: number;
  /** Measure again when the wrapper or the content resizes. @default true */
  autoResize?: boolean;
  /** Return true to let a node under the pointer scroll natively. */
  prevent?: (node: HTMLElement) => boolean;
  /** Change or veto (return false) wheel and touch input before it is used. */
  virtualScroll?: (data: VirtualScrollData) => boolean;
  /** Let a nested instance hand the scroll to its parent at its edges. @default true */
  overscroll?: boolean;
  /** Run its own requestAnimationFrame loop. @default false */
  autoRaf?: boolean;
  /** Scroll smoothly to same-page anchor links; an object is passed to scrollTo. @default false */
  anchors?: boolean | ScrollToOptions;
  /** Stop and start with the wrapper's overflow (hidden/clip). @default false */
  autoToggle?: boolean;
  /** Nested scrollable elements: false (not detected), true (native) or 'smooth' (own instance). @default false */
  allowNestedScroll?: boolean | 'smooth';
  /** @deprecated use naiveDimensions */
  __experimental__naiveDimensions?: boolean;
  /** Read the limit from the root element on every access. @default false */
  naiveDimensions?: boolean;
  /** Stop the inertia when an internal link to another page is clicked. @default false */
  stopInertiaOnNavigate?: boolean;
  /** Honor prefers-reduced-motion: no smoothing, instant programmatic scrolls. @default true */
  respectReducedMotion?: boolean;
};

type OptionalPick<T, F extends keyof T> = Omit<T, F> & Partial<Pick<T, F>>;
export type ResolvedLenisOptions = OptionalPick<
  Required<LenisOptions>,
  'duration' | 'easing' | 'prevent' | 'virtualScroll' | '__experimental__naiveDimensions'
>;

declare global {
  interface Window {
    lenisVersion: string;
    lenis: { version?: string; horizontal?: boolean; snap?: boolean; touch?: boolean };
  }
}

export function clamp(min: number, input: number, max: number): number {
  return Math.max(min, Math.min(input, max));
}

export function lerp(x: number, y: number, t: number): number {
  return (1 - t) * x + t * y;
}

/** Frame-rate independent lerp: `lambda` is per second, `deltaTime` in seconds. */
export function damp(x: number, y: number, lambda: number, deltaTime: number): number {
  return lerp(x, y, 1 - Math.exp(-lambda * deltaTime));
}

export function modulo(n: number, d: number): number {
  return ((n % d) + d) % d;
}

export const defaultEasing: EasingFunction = (t) => Math.min(1, 1.001 - 2 ** (-10 * t));

/** A lerp animation settles once it is this close to its target (px). */
const EPSILON = 0.5;

/** One running scroll animation, advanced by Lenis.raf. */
export class Animate {
  isRunning = false;
  value = 0;
  from = 0;
  to = 0;
  currentTime = 0;
  lerp?: number;
  duration?: number;
  easing?: EasingFunction;
  onUpdate?: OnUpdateCallback;

  advance(deltaTime: number): void {
    if (!this.isRunning) return;
    let completed = false;
    if (this.duration && this.easing) {
      this.currentTime += deltaTime;
      const linear = clamp(0, this.currentTime / this.duration, 1);
      completed = linear >= 1;
      const eased = completed ? 1 : this.easing(linear);
      this.value = this.from + (this.to - this.from) * eased;
    } else if (this.lerp) {
      this.value = damp(this.value, this.to, this.lerp * 60, deltaTime);
      if (Math.abs(this.to - this.value) < EPSILON) {
        this.value = this.to;
        completed = true;
      }
    } else {
      this.value = this.to;
      completed = true;
    }
    if (completed) this.stop();
    this.onUpdate?.(this.value, completed);
  }

  stop(): void {
    this.isRunning = false;
  }

  fromTo(from: number, to: number, { lerp, duration, easing, onStart, onUpdate }: FromToOptions): void {
    this.from = this.value = from;
    this.to = to;
    this.lerp = lerp;
    this.duration = duration;
    this.easing = easing;
    this.currentTime = 0;
    this.isRunning = true;
    onStart?.();
    this.onUpdate = onUpdate;
  }
}

function debounce<A extends unknown[]>(callback: (...args: A) => void, delay: number): (...args: A) => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return (...args: A) => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      callback(...args);
    }, delay);
  };
}

function isWindow(v: unknown): v is Window {
  return typeof window !== 'undefined' && v === window;
}

/** Sizes of the wrapper and its content, measured again on resize. */
export class Dimensions {
  width = 0;
  height = 0;
  scrollHeight = 0;
  scrollWidth = 0;
  private debouncedResize?: () => void;
  private wrapperResizeObserver?: ResizeObserver;
  private contentResizeObserver?: ResizeObserver;

  constructor(
    private wrapper: HTMLElement | Window | Element,
    private content: HTMLElement | Element,
    { autoResize = true, debounce: delay = 250 }: { autoResize?: boolean; debounce?: number } = {},
  ) {
    if (autoResize) {
      this.debouncedResize = debounce(this.resize, delay);
      if (isWindow(this.wrapper)) {
        window.addEventListener('resize', this.debouncedResize);
      } else if (typeof ResizeObserver !== 'undefined') {
        this.wrapperResizeObserver = new ResizeObserver(this.debouncedResize);
        this.wrapperResizeObserver.observe(this.wrapper as Element);
      }
      if (typeof ResizeObserver !== 'undefined') {
        this.contentResizeObserver = new ResizeObserver(this.debouncedResize);
        this.contentResizeObserver.observe(this.content);
      }
    }
    this.resize();
  }

  destroy(): void {
    this.wrapperResizeObserver?.disconnect();
    this.contentResizeObserver?.disconnect();
    if (isWindow(this.wrapper) && this.debouncedResize) window.removeEventListener('resize', this.debouncedResize);
  }

  resize = (): void => {
    this.onWrapperResize();
    this.onContentResize();
  };

  onWrapperResize = (): void => {
    if (isWindow(this.wrapper)) {
      this.width = window.innerWidth;
      this.height = window.innerHeight;
    } else {
      this.width = (this.wrapper as Element).clientWidth;
      this.height = (this.wrapper as Element).clientHeight;
    }
  };

  onContentResize = (): void => {
    const el = isWindow(this.wrapper) ? this.content : (this.wrapper as Element);
    this.scrollHeight = el.scrollHeight;
    this.scrollWidth = el.scrollWidth;
  };

  get limit(): { x: number; y: number } {
    return { x: this.scrollWidth - this.width, y: this.scrollHeight - this.height };
  }
}

type Listener = (...args: any[]) => void;

export class Emitter {
  events: Record<string, Listener[]> = {};

  emit(event: string, ...args: unknown[]): void {
    const callbacks = this.events[event] || [];
    for (let i = 0, n = callbacks.length; i < n; i++) callbacks[i]?.(...args);
  }

  on(event: string, cb: Listener): () => void {
    if (this.events[event]) this.events[event].push(cb);
    else this.events[event] = [cb];
    return () => {
      this.events[event] = this.events[event]?.filter((i) => cb !== i);
    };
  }

  off(event: string, cb: Listener): void {
    this.events[event] = this.events[event]?.filter((i) => cb !== i);
  }

  destroy(): void {
    this.events = {};
  }
}

const LINE_HEIGHT = 100 / 6;
const listenerOptions: AddEventListenerOptions = { passive: false };

/** Pixels per wheel delta unit: deltaMode 1 is lines, 2 is pages. */
export function deltaMultiplier(deltaMode: number, size: number): number {
  if (deltaMode === 1) return LINE_HEIGHT;
  if (deltaMode === 2) return size;
  return 1;
}

type LenisInputEvent = (WheelEvent | TouchEvent) & { lenisStopPropagation?: boolean };

/** Wheel and touch input normalized to pixel deltas. */
export class VirtualScroll {
  touchStart = { x: 0, y: 0 };
  lastDelta = { x: 0, y: 0 };
  window = { width: 0, height: 0 };
  private emitter = new Emitter();

  constructor(
    private element: Window | HTMLElement | Element,
    private options: { wheelMultiplier: number; touchMultiplier: number } = { wheelMultiplier: 1, touchMultiplier: 1 },
  ) {
    window.addEventListener('resize', this.onWindowResize);
    this.onWindowResize();
    this.element.addEventListener('wheel', this.onWheel as EventListener, listenerOptions);
    this.element.addEventListener('touchstart', this.onTouchStart as EventListener, listenerOptions);
    this.element.addEventListener('touchmove', this.onTouchMove as EventListener, listenerOptions);
    this.element.addEventListener('touchend', this.onTouchEnd as EventListener, listenerOptions);
  }

  on(event: 'scroll', callback: VirtualScrollCallback): () => void {
    return this.emitter.on(event, callback);
  }

  destroy(): void {
    this.emitter.destroy();
    window.removeEventListener('resize', this.onWindowResize);
    this.element.removeEventListener('wheel', this.onWheel as EventListener, listenerOptions);
    this.element.removeEventListener('touchstart', this.onTouchStart as EventListener, listenerOptions);
    this.element.removeEventListener('touchmove', this.onTouchMove as EventListener, listenerOptions);
    this.element.removeEventListener('touchend', this.onTouchEnd as EventListener, listenerOptions);
  }

  private point(event: TouchEvent): { clientX: number; clientY: number } {
    return event.targetTouches && event.targetTouches[0] ? event.targetTouches[0] : (event as unknown as { clientX: number; clientY: number });
  }

  onTouchStart = (event: TouchEvent): void => {
    const { clientX, clientY } = this.point(event);
    this.touchStart.x = clientX;
    this.touchStart.y = clientY;
    this.lastDelta = { x: 0, y: 0 };
    this.emitter.emit('scroll', { deltaX: 0, deltaY: 0, event });
  };

  onTouchMove = (event: TouchEvent): void => {
    const { clientX, clientY } = this.point(event);
    const deltaX = -(clientX - this.touchStart.x) * this.options.touchMultiplier;
    const deltaY = -(clientY - this.touchStart.y) * this.options.touchMultiplier;
    this.touchStart.x = clientX;
    this.touchStart.y = clientY;
    this.lastDelta = { x: deltaX, y: deltaY };
    this.emitter.emit('scroll', { deltaX, deltaY, event });
  };

  onTouchEnd = (event: TouchEvent): void => {
    this.emitter.emit('scroll', { deltaX: this.lastDelta.x, deltaY: this.lastDelta.y, event });
  };

  onWheel = (event: WheelEvent): void => {
    let { deltaX, deltaY } = event;
    deltaX *= deltaMultiplier(event.deltaMode, this.window.width) * this.options.wheelMultiplier;
    deltaY *= deltaMultiplier(event.deltaMode, this.window.height) * this.options.wheelMultiplier;
    this.emitter.emit('scroll', { deltaX, deltaY, event });
  };

  onWindowResize = (): void => {
    this.window = { width: window.innerWidth, height: window.innerHeight };
  };
}

const registry = new WeakMap<Element, Lenis>();
const SCROLLABLE = ['auto', 'overlay', 'scroll'];

interface NestedCache {
  time?: number;
  hasOverflowX?: boolean;
  hasOverflowY?: boolean;
  isScrollableX?: boolean;
  isScrollableY?: boolean;
  scrollWidth?: number;
  scrollHeight?: number;
  clientWidth?: number;
  clientHeight?: number;
  hasOverscrollBehaviorX?: boolean;
  hasOverscrollBehaviorY?: boolean;
}

/**
 * Smooth scroll for the window or an element. Call `raf(time)` every frame
 * (or pass `autoRaf: true`); the instance animates the native scroll position
 * toward the target set by wheel/touch input and `scrollTo`.
 */
export class Lenis {
  private _isScrolling: Scrolling = false;
  private _isStopped = false;
  private _isLocked = false;
  private _preventNextNativeScrollEvent = false;
  private _resetVelocityTimeout: ReturnType<typeof setTimeout> | null = null;
  private _rafId: number | null = null;
  private _isDraggingSelection = false;
  private readonly nestedInstances = new Set<Lenis>();
  private _nestedSweepFrame = 0;
  private _isAdopted = false;
  private readonly reducedMotionMediaQuery: MediaQueryList | null;

  /** Whether a finger is on the screen. */
  isTouching?: boolean;
  /** Whether the device runs iOS. */
  isIos: boolean;
  /** The time (ms) of the last raf call. */
  time = 0;
  /** The userData of the running scrollTo, passed through the scroll events. */
  userData: UserData = {};
  lastVelocity = 0;
  velocity = 0;
  direction: 1 | -1 | 0 = 0;
  options: ResolvedLenisOptions;
  targetScroll: number;
  animatedScroll: number;
  private readonly animate = new Animate();
  private readonly emitter = new Emitter();
  readonly dimensions: Dimensions;
  private readonly virtualScroll: VirtualScroll;

  /** The instance mounted on `element` (document.documentElement for the window one). */
  static get(element: Element): Lenis | undefined {
    return registry.get(element);
  }

  constructor({
    wrapper = window,
    content = document.documentElement,
    eventsTarget = wrapper,
    smoothWheel = true,
    syncTouch = false,
    syncTouchLerp = 0.075,
    touchInertiaExponent = 1.7,
    duration,
    easing,
    lerp = 0.1,
    infinite = false,
    orientation = 'vertical',
    gestureOrientation = orientation === 'horizontal' ? 'both' : 'vertical',
    touchMultiplier = 1,
    wheelMultiplier = 1,
    autoResize = true,
    prevent,
    virtualScroll,
    overscroll = true,
    autoRaf = false,
    anchors = false,
    autoToggle = false,
    allowNestedScroll = false,
    __experimental__naiveDimensions = false,
    naiveDimensions = __experimental__naiveDimensions,
    stopInertiaOnNavigate = false,
    respectReducedMotion = true,
  }: LenisOptions = {}) {
    window.lenisVersion = version;
    if (!window.lenis) window.lenis = {};
    window.lenis.version = version;
    if (orientation === 'horizontal') window.lenis.horizontal = true;
    if (syncTouch === true) window.lenis.touch = true;
    this.isIos = /(iPad|iPhone|iPod)/g.test(navigator.userAgent);
    this.reducedMotionMediaQuery = typeof window.matchMedia === 'function' ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
    if (!wrapper || wrapper === document.documentElement) wrapper = window;
    if (typeof duration === 'number' && typeof easing !== 'function') easing = defaultEasing;
    else if (typeof easing === 'function' && typeof duration !== 'number') duration = 1;
    this.options = {
      wrapper,
      content,
      eventsTarget,
      smoothWheel,
      syncTouch,
      syncTouchLerp,
      touchInertiaExponent,
      duration,
      easing,
      lerp,
      infinite,
      gestureOrientation,
      orientation,
      touchMultiplier,
      wheelMultiplier,
      autoResize,
      prevent,
      virtualScroll,
      overscroll,
      autoRaf,
      anchors,
      autoToggle,
      allowNestedScroll,
      naiveDimensions,
      stopInertiaOnNavigate,
      respectReducedMotion,
    };
    this.dimensions = new Dimensions(wrapper, content, { autoResize });
    this.updateClassName();
    this.targetScroll = this.animatedScroll = this.actualScroll;
    this.options.wrapper.addEventListener('scroll', this.onNativeScroll);
    this.options.wrapper.addEventListener('scrollend', this.onScrollEnd, { capture: true });
    if (this.options.anchors || this.options.stopInertiaOnNavigate) this.options.wrapper.addEventListener('click', this.onClick as EventListener);
    this.options.wrapper.addEventListener('pointerdown', this.onPointerDown as EventListener);
    this.virtualScroll = new VirtualScroll(eventsTarget, { touchMultiplier, wheelMultiplier });
    this.virtualScroll.on('scroll', this.onVirtualScroll);
    if (this.options.autoToggle) {
      this.checkOverflow();
      this.rootElement.addEventListener('transitionend', this.onTransitionEnd as EventListener);
    }
    registry.set(this.rootElement, this);
    // The page scroller: the Krate router scrolls through it on soft
    // navigations (see router.ts).
    if (isWindow(this.options.wrapper)) registerPageScroller(this);
    if (this.options.autoRaf) this._rafId = requestAnimationFrame(this.raf);
  }

  /** Remove the listeners and the classes; destroys adopted nested instances too. */
  destroy(): void {
    for (const child of this.nestedInstances) child.destroy();
    this.nestedInstances.clear();
    if (registry.get(this.rootElement) === this) registry.delete(this.rootElement);
    unregisterPageScroller(this);
    this.emitter.destroy();
    if (this._resetVelocityTimeout !== null) {
      clearTimeout(this._resetVelocityTimeout);
      this._resetVelocityTimeout = null;
    }
    this.options.wrapper.removeEventListener('scroll', this.onNativeScroll);
    this.options.wrapper.removeEventListener('scrollend', this.onScrollEnd, { capture: true });
    this.options.wrapper.removeEventListener('pointerdown', this.onPointerDown as EventListener);
    if (this.options.anchors || this.options.stopInertiaOnNavigate) this.options.wrapper.removeEventListener('click', this.onClick as EventListener);
    if (this.options.autoToggle) this.rootElement.removeEventListener('transitionend', this.onTransitionEnd as EventListener);
    this.virtualScroll.destroy();
    this.dimensions.destroy();
    this.cleanUpClassName();
    if (this._rafId) cancelAnimationFrame(this._rafId);
    this._rafId = null;
  }

  on(event: 'scroll', callback: ScrollCallback): () => void;
  on(event: 'virtual-scroll', callback: VirtualScrollCallback): () => void;
  on(event: LenisEvent, callback: Listener): () => void {
    return this.emitter.on(event, callback);
  }

  off(event: 'scroll', callback: ScrollCallback): void;
  off(event: 'virtual-scroll', callback: VirtualScrollCallback): void;
  off(event: LenisEvent, callback: Listener): void {
    this.emitter.off(event, callback);
  }

  // A smooth scroll ends with Lenis's own scrollend (a CustomEvent); the
  // browser's, fired between animation frames, is held back.
  private onScrollEnd = (e: Event): void => {
    if (!(e instanceof CustomEvent)) {
      if (this.isScrolling === 'smooth' || this.isScrolling === false) e.stopPropagation();
    }
  };

  private dispatchScrollendEvent = (): void => {
    this.options.wrapper.dispatchEvent(
      new CustomEvent('scrollend', { bubbles: isWindow(this.options.wrapper), detail: { lenisScrollEnd: true } }),
    );
  };

  get overflow(): string {
    const property = this.isHorizontal ? 'overflow-x' : 'overflow-y';
    return getComputedStyle(this.rootElement).getPropertyValue(property);
  }

  private checkOverflow(): void {
    if (['hidden', 'clip'].includes(this.overflow)) this.internalStop();
    else this.internalStart();
  }

  private onTransitionEnd = (event: TransitionEvent): void => {
    if (event.propertyName?.includes('overflow') && event.target === this.rootElement) this.checkOverflow();
  };

  private setScroll(scroll: number): void {
    const behavior = 'instant' as ScrollBehavior;
    if (this.isHorizontal) this.options.wrapper.scrollTo({ left: scroll, behavior });
    else this.options.wrapper.scrollTo({ top: scroll, behavior });
  }

  private onClick = (event: MouseEvent): void => {
    const urls = event
      .composedPath()
      .filter((node): node is HTMLAnchorElement => node instanceof HTMLAnchorElement && !!node.href)
      .map((a) => new URL(a.href));
    const current = new URL(window.location.href);
    if (this.options.anchors) {
      const anchor = urls.find((u) => current.host === u.host && current.pathname === u.pathname && u.hash);
      if (anchor) {
        const options = typeof this.options.anchors === 'object' && this.options.anchors ? this.options.anchors : undefined;
        this.scrollTo(decodeURIComponent(anchor.hash), options);
        return;
      }
    }
    if (this.options.stopInertiaOnNavigate) {
      if (urls.some((u) => current.host === u.host && current.pathname !== u.pathname)) {
        this.reset();
        return;
      }
    }
  };

  private onPointerDown = (event: PointerEvent): void => {
    // A middle click starts the browser's autoscroll.
    if (event.button === 1) this.reset();
  };

  private isTouchOnSelectionHandle(event: TouchEvent): boolean {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) return false;
    const touch = event.targetTouches[0] ?? event.changedTouches[0];
    if (!touch) return false;
    const rects = selection.getRangeAt(0).getClientRects();
    if (rects.length === 0) return false;
    const first = rects[0]!;
    const last = rects[rects.length - 1]!;
    const radius = 40;
    return (
      Math.hypot(touch.clientX - first.left, touch.clientY - first.top) <= radius ||
      Math.hypot(touch.clientX - last.right, touch.clientY - last.bottom) <= radius
    );
  }

  private onVirtualScroll = (data: VirtualScrollData): void => {
    if (typeof this.options.virtualScroll === 'function' && this.options.virtualScroll(data) === false) return;
    const { deltaX, deltaY } = data;
    const event = data.event as LenisInputEvent;
    this.emitter.emit('virtual-scroll', { deltaX, deltaY, event });
    // Pinch zoom.
    if (event.ctrlKey) return;
    // A nested instance already took this event.
    if (event.lenisStopPropagation) return;
    const isTouch = event.type.includes('touch');
    const isWheel = event.type.includes('wheel');
    if (isTouch && this.isIos) {
      if (event.type === 'touchstart') this._isDraggingSelection = this.isTouchOnSelectionHandle(event as TouchEvent);
      if (this._isDraggingSelection) {
        if (event.type === 'touchend') this._isDraggingSelection = false;
        return;
      }
    }
    this.isTouching = event.type === 'touchstart' || event.type === 'touchmove';
    const isClickOrTap = deltaX === 0 && deltaY === 0;
    if (this.options.syncTouch && isTouch && event.type === 'touchstart' && isClickOrTap && !this.isStopped && !this.isLocked) {
      this.reset();
      return;
    }
    const isUnknownGesture =
      (this.options.gestureOrientation === 'vertical' && deltaY === 0) ||
      (this.options.gestureOrientation === 'horizontal' && deltaX === 0);
    const isSmoothNested = this.options.allowNestedScroll === 'smooth';
    if (isClickOrTap) return;
    if (isUnknownGesture && !isSmoothNested) return;
    const gesture = Math.abs(deltaX) >= Math.abs(deltaY) ? 'horizontal' : 'vertical';
    if (this._isAdopted && gesture !== (this.isHorizontal ? 'horizontal' : 'vertical')) return;

    let path = event.composedPath();
    path = path.slice(0, path.indexOf(this.rootElement));
    const prevent = this.options.prevent;
    const isPrevented = (node: HTMLElement): boolean =>
      (typeof prevent === 'function' && prevent(node)) ||
      node.hasAttribute?.('data-lenis-prevent') ||
      (gesture === 'vertical' && node.hasAttribute?.('data-lenis-prevent-vertical')) ||
      (gesture === 'horizontal' && node.hasAttribute?.('data-lenis-prevent-horizontal')) ||
      (isTouch && node.hasAttribute?.('data-lenis-prevent-touch')) ||
      (isWheel && node.hasAttribute?.('data-lenis-prevent-wheel'));
    const nested = path.find(
      (node): node is HTMLElement =>
        node instanceof HTMLElement && (isPrevented(node) || (!!this.options.allowNestedScroll && this.hasNestedScroll(node, { deltaX, deltaY }))),
    );
    if (nested) {
      if (
        isSmoothNested &&
        ((isWheel && this.options.smoothWheel) || (isTouch && this.options.syncTouch)) &&
        !path.slice(path.indexOf(nested)).some((node) => node instanceof HTMLElement && isPrevented(node)) &&
        this.isNestedAdoptable(nested)
      ) {
        this.adoptNestedScroller(nested, data);
      }
      return;
    }
    if (isUnknownGesture) return;
    if (this.isStopped || this.isLocked) {
      if (event.cancelable) event.preventDefault();
      return;
    }
    if (!((this.options.syncTouch && isTouch) || (this.options.smoothWheel && isWheel))) {
      this.isScrolling = 'native';
      this.animate.stop();
      this.settleNativeScrollLater();
      event.lenisStopPropagation = true;
      return;
    }
    let delta = deltaY;
    if (this.options.gestureOrientation === 'both') delta = Math.abs(deltaY) > Math.abs(deltaX) ? deltaY : deltaX;
    else if (this.options.gestureOrientation === 'horizontal') delta = deltaX;
    const edgeDelta = this._isAdopted ? delta : deltaY;
    if (
      !this.options.overscroll ||
      this.options.infinite ||
      (!isWindow(this.options.wrapper) &&
        this.limit > 0 &&
        ((this.animatedScroll > 0 && this.animatedScroll < this.limit) ||
          (this.animatedScroll === 0 && edgeDelta > 0) ||
          (this.animatedScroll === this.limit && edgeDelta < 0)))
    ) {
      event.lenisStopPropagation = true;
    }
    if (event.cancelable) event.preventDefault();
    const isSyncTouch = isTouch && this.options.syncTouch;
    const hasTouchInertia = isTouch && event.type === 'touchend';
    if (hasTouchInertia) delta = Math.sign(delta) * Math.abs(this.velocity) ** this.options.touchInertiaExponent;
    this.scrollTo(this.targetScroll + delta, {
      programmatic: false,
      ...(isSyncTouch
        ? { lerp: hasTouchInertia ? this.options.syncTouchLerp : 1 }
        : { lerp: this.options.lerp, duration: this.options.duration, easing: this.options.easing }),
    });
  };

  /** Measure the wrapper and content again and sync to the native position. */
  resize(): void {
    this.sweepNestedInstances();
    this.dimensions.resize();
    this.animatedScroll = this.targetScroll = this.actualScroll;
    this.emit();
  }

  private emit(): void {
    this.emitter.emit('scroll', this);
  }

  private onNativeScroll = (): void => {
    if (this._resetVelocityTimeout !== null) {
      clearTimeout(this._resetVelocityTimeout);
      this._resetVelocityTimeout = null;
    }
    if (this._preventNextNativeScrollEvent) {
      this._preventNextNativeScrollEvent = false;
      return;
    }
    if (this.isScrolling === false || this.isScrolling === 'native') {
      const last = this.animatedScroll;
      this.animatedScroll = this.targetScroll = this.actualScroll;
      this.lastVelocity = this.velocity;
      this.velocity = this.animatedScroll - last;
      this.direction = Math.sign(this.animatedScroll - last) as 1 | -1 | 0;
      if (!this.isStopped) this.isScrolling = 'native';
      this.emit();
      this.settleNativeScrollLater();
    }
  };

  /** A native scroll ends 400ms after its last scroll event. */
  private settleNativeScrollLater(): void {
    if (this._resetVelocityTimeout !== null) clearTimeout(this._resetVelocityTimeout);
    this._resetVelocityTimeout = setTimeout(() => {
      this._resetVelocityTimeout = null;
      if (this.isScrolling === 'smooth') return;
      if (this.isScrolling === false && this.velocity === 0) return;
      this.lastVelocity = this.velocity;
      this.velocity = 0;
      this.isScrolling = false;
      this.emit();
    }, 400);
  }

  /** Stop the animation and sync to the native position. */
  reset(): void {
    this.isLocked = false;
    this.isScrolling = false;
    this.animatedScroll = this.targetScroll = this.actualScroll;
    this.lastVelocity = this.velocity = 0;
    this.animate.stop();
  }

  /** Resume after stop(). */
  start(): void {
    if (!this.isStopped) return;
    if (this.options.autoToggle) {
      this.rootElement.style.removeProperty('overflow');
      return;
    }
    this.internalStart();
  }

  private internalStart(): void {
    if (!this.isStopped) return;
    this.reset();
    this.isStopped = false;
    this.emit();
  }

  /** Stop scrolling: input is ignored and the lenis-stopped class is set. */
  stop(): void {
    if (this.isStopped) return;
    if (this.options.autoToggle) {
      this.rootElement.style.setProperty('overflow', 'clip');
      return;
    }
    this.internalStop();
  }

  private internalStop(): void {
    if (this.isStopped) return;
    this.reset();
    this.isStopped = true;
    this.emit();
  }

  /** Advance the animation; `time` in ms from requestAnimationFrame or another clock. */
  raf = (time: number): void => {
    const deltaTime = time - (this.time || time);
    this.time = time;
    this.animate.advance(deltaTime * 0.001);
    if (this.nestedInstances.size > 0) {
      for (const child of this.nestedInstances) child.raf(time);
      if (++this._nestedSweepFrame >= 60) {
        this._nestedSweepFrame = 0;
        this.sweepNestedInstances();
      }
    }
    if (this.options.autoRaf) this._rafId = requestAnimationFrame(this.raf);
  };

  /**
   * Scroll to a position, an element, a selector, '#id', or a keyword (top,
   * left, start, bottom, right, end).
   */
  scrollTo(
    _target: number | string | Element,
    {
      offset = 0,
      immediate = false,
      lock = false,
      programmatic = true,
      lerp = programmatic ? this.options.lerp : undefined,
      duration = programmatic ? this.options.duration : undefined,
      easing = programmatic ? this.options.easing : undefined,
      onStart,
      onComplete,
      force = false,
      userData,
    }: ScrollToOptions = {},
  ): void {
    if (this.prefersReducedMotion) {
      if (programmatic) immediate = true;
      else {
        lerp = 1;
        duration = undefined;
        easing = undefined;
      }
    }
    if ((this.isStopped || this.isLocked) && !force) return;
    let target: number | string | Element = _target;
    let adjustedOffset = offset;
    if (typeof target === 'string' && ['top', 'left', 'start', '#'].includes(target)) {
      target = 0;
    } else if (typeof target === 'string' && ['bottom', 'right', 'end'].includes(target)) {
      target = this.limit;
    } else {
      let node: Element | null = null;
      if (typeof target === 'string') {
        node = target.startsWith('#') ? document.getElementById(target.slice(1)) : document.querySelector(target);
        if (!node) {
          if (target === '#top') target = 0;
          else console.warn('Lenis: Target not found', target);
        }
      } else if (target instanceof Element) {
        node = target;
      }
      if (node) {
        if (!isWindow(this.options.wrapper)) {
          const wrapperRect = this.rootElement.getBoundingClientRect();
          adjustedOffset -= this.isHorizontal ? wrapperRect.left : wrapperRect.top;
        }
        const rect = node.getBoundingClientRect();
        const targetStyle = getComputedStyle(node);
        const scrollMargin = Number.parseFloat(this.isHorizontal ? targetStyle.scrollMarginLeft : targetStyle.scrollMarginTop);
        const containerStyle = getComputedStyle(this.rootElement);
        const scrollPadding = Number.parseFloat(this.isHorizontal ? containerStyle.scrollPaddingLeft : containerStyle.scrollPaddingTop);
        target =
          (this.isHorizontal ? rect.left : rect.top) +
          this.animatedScroll -
          (Number.isNaN(scrollMargin) ? 0 : scrollMargin) -
          (Number.isNaN(scrollPadding) ? 0 : scrollPadding);
      }
    }
    if (typeof target !== 'number') return;
    target += adjustedOffset;
    if (this.options.infinite) {
      if (programmatic) {
        this.targetScroll = this.animatedScroll = this.scroll;
        const distance = target - this.animatedScroll;
        if (distance > this.limit / 2) target -= this.limit;
        else if (distance < -this.limit / 2) target += this.limit;
      }
    } else {
      target = clamp(0, target, this.limit);
    }
    if (target === this.targetScroll) {
      onStart?.(this);
      onComplete?.(this);
      return;
    }
    this.userData = userData ?? {};
    if (immediate) {
      this.animatedScroll = this.targetScroll = target;
      this.setScroll(this.scroll);
      this.reset();
      this.preventNextNativeScrollEvent();
      this.emit();
      onComplete?.(this);
      this.userData = {};
      requestAnimationFrame(() => this.dispatchScrollendEvent());
      return;
    }
    if (!programmatic) this.targetScroll = target;
    if (typeof duration === 'number' && typeof easing !== 'function') easing = defaultEasing;
    else if (typeof easing === 'function' && typeof duration !== 'number') duration = 1;
    this.animate.fromTo(this.animatedScroll, target, {
      duration,
      easing,
      lerp,
      onStart: () => {
        if (lock) this.isLocked = true;
        this.isScrolling = 'smooth';
        onStart?.(this);
      },
      onUpdate: (value, completed) => {
        this.isScrolling = 'smooth';
        this.lastVelocity = this.velocity;
        this.velocity = value - this.animatedScroll;
        this.direction = Math.sign(this.velocity) as 1 | -1 | 0;
        this.animatedScroll = value;
        this.setScroll(this.scroll);
        if (programmatic) this.targetScroll = value;
        if (!completed) this.emit();
        if (completed) {
          this.reset();
          this.emit();
          onComplete?.(this);
          this.userData = {};
          requestAnimationFrame(() => this.dispatchScrollendEvent());
          // The scroll event of the last setScroll is ours.
          this.preventNextNativeScrollEvent();
        }
      },
    });
  }

  private preventNextNativeScrollEvent(): void {
    this._preventNextNativeScrollEvent = true;
    requestAnimationFrame(() => {
      this._preventNextNativeScrollEvent = false;
    });
  }

  private sweepNestedInstances(): void {
    for (const child of this.nestedInstances) {
      if (!child.rootElement.isConnected) {
        this.nestedInstances.delete(child);
        child.destroy();
      }
    }
  }

  private isNestedAdoptable(element: HTMLElement): boolean {
    if (registry.has(element)) return false;
    if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement || element instanceof HTMLSelectElement || element.isContentEditable) return false;
    return true;
  }

  // allowNestedScroll: 'smooth' mounts an instance with this one's config on
  // the nested scroller and hands it the gesture in flight.
  private adoptNestedScroller(element: HTMLElement, data: VirtualScrollData): void {
    const style = getComputedStyle(element);
    const scrollableX = SCROLLABLE.includes(style.overflowX) && element.scrollWidth > element.clientWidth;
    const scrollableY = SCROLLABLE.includes(style.overflowY) && element.scrollHeight > element.clientHeight;
    const orientation: Orientation = scrollableX && !scrollableY ? 'horizontal' : 'vertical';
    const pageHorizontal = window.lenis?.horizontal;
    const o = this.options;
    const child = new Lenis({
      wrapper: element,
      content: element.firstElementChild ?? element,
      eventsTarget: element,
      orientation,
      gestureOrientation: orientation,
      smoothWheel: o.smoothWheel,
      syncTouch: o.syncTouch,
      syncTouchLerp: o.syncTouchLerp,
      touchInertiaExponent: o.touchInertiaExponent,
      duration: o.duration,
      easing: o.easing,
      lerp: o.lerp,
      touchMultiplier: o.touchMultiplier,
      wheelMultiplier: o.wheelMultiplier,
      autoResize: o.autoResize,
      prevent: o.prevent,
      overscroll: o.overscroll,
      allowNestedScroll: o.allowNestedScroll,
      naiveDimensions: o.naiveDimensions,
      respectReducedMotion: o.respectReducedMotion,
      infinite: false,
      anchors: false,
      autoToggle: false,
      stopInertiaOnNavigate: false,
      autoRaf: false,
    });
    child._isAdopted = true;
    if (window.lenis) window.lenis.horizontal = pageHorizontal;
    this.nestedInstances.add(child);
    if (data.event.type.includes('touch')) {
      child.virtualScroll.touchStart.x = this.virtualScroll.touchStart.x;
      child.virtualScroll.touchStart.y = this.virtualScroll.touchStart.y;
      child.virtualScroll.lastDelta.x = this.virtualScroll.lastDelta.x;
      child.virtualScroll.lastDelta.y = this.virtualScroll.lastDelta.y;
    }
    child.onVirtualScroll(data);
  }

  // Whether `node` can scroll in the gesture's direction (measurements are
  // cached for 2s on the node).
  private hasNestedScroll(node: HTMLElement & { _lenis?: NestedCache }, { deltaX, deltaY }: { deltaX: number; deltaY: number }): boolean {
    const now = Date.now();
    const cache = (node._lenis ??= {});
    if (now - (cache.time ?? 0) > 2000) {
      cache.time = now;
      const cs = window.getComputedStyle(node);
      cache.hasOverflowX = SCROLLABLE.includes(cs.overflowX);
      cache.hasOverflowY = SCROLLABLE.includes(cs.overflowY);
      cache.hasOverscrollBehaviorX = cs.overscrollBehaviorX === 'auto';
      cache.hasOverscrollBehaviorY = cs.overscrollBehaviorY === 'auto';
      if (!(cache.hasOverflowX || cache.hasOverflowY)) return false;
      cache.scrollWidth = node.scrollWidth;
      cache.scrollHeight = node.scrollHeight;
      cache.clientWidth = node.clientWidth;
      cache.clientHeight = node.clientHeight;
      cache.isScrollableX = cache.scrollWidth > cache.clientWidth;
      cache.isScrollableY = cache.scrollHeight > cache.clientHeight;
    }
    if (!((cache.hasOverflowX && cache.isScrollableX) || (cache.hasOverflowY && cache.isScrollableY))) return false;
    const horizontal = Math.abs(deltaX) >= Math.abs(deltaY);
    const scroll = Math.round(horizontal ? node.scrollLeft : node.scrollTop);
    const maxScroll = horizontal ? (cache.scrollWidth ?? 0) - (cache.clientWidth ?? 0) : (cache.scrollHeight ?? 0) - (cache.clientHeight ?? 0);
    const delta = horizontal ? deltaX : deltaY;
    const hasOverflow = horizontal ? cache.hasOverflowX : cache.hasOverflowY;
    const isScrollable = horizontal ? cache.isScrollableX : cache.isScrollableY;
    const overscrollAuto = horizontal ? cache.hasOverscrollBehaviorX : cache.hasOverscrollBehaviorY;
    if (!overscrollAuto && (scroll >= maxScroll || scroll <= 0)) return true;
    return (delta > 0 ? scroll < maxScroll : scroll > 0) && !!hasOverflow && !!isScrollable;
  }

  /** The element the classes go on: the wrapper, or <html> for the window. */
  get rootElement(): HTMLElement {
    return (isWindow(this.options.wrapper) ? document.documentElement : this.options.wrapper) as HTMLElement;
  }

  /** The largest scroll value. */
  get limit(): number {
    if (this.options.naiveDimensions) {
      if (this.isHorizontal) return this.rootElement.scrollWidth - this.rootElement.clientWidth;
      return this.rootElement.scrollHeight - this.rootElement.clientHeight;
    }
    return this.dimensions.limit[this.isHorizontal ? 'x' : 'y'];
  }

  get isHorizontal(): boolean {
    return this.options.orientation === 'horizontal';
  }

  /** The native scroll position. */
  get actualScroll(): number {
    const w = this.options.wrapper as Window & HTMLElement;
    return this.isHorizontal ? (w.scrollX ?? w.scrollLeft) : (w.scrollY ?? w.scrollTop);
  }

  /** The animated position (wrapped into [0, limit) when infinite). */
  get scroll(): number {
    return this.options.infinite ? modulo(this.animatedScroll, this.limit) : this.animatedScroll;
  }

  /** scroll / limit (1 when there is nothing to scroll). */
  get progress(): number {
    return this.limit === 0 ? 1 : this.scroll / this.limit;
  }

  /** false, 'native' or 'smooth'. */
  get isScrolling(): Scrolling {
    return this._isScrolling;
  }

  private set isScrolling(value: Scrolling) {
    if (this._isScrolling !== value) {
      this._isScrolling = value;
      this.updateClassName();
    }
  }

  get isStopped(): boolean {
    return this._isStopped;
  }

  private set isStopped(value: boolean) {
    if (this._isStopped !== value) {
      this._isStopped = value;
      this.updateClassName();
    }
  }

  get isLocked(): boolean {
    return this._isLocked;
  }

  private set isLocked(value: boolean) {
    if (this._isLocked !== value) {
      this._isLocked = value;
      this.updateClassName();
    }
  }

  get isSmooth(): boolean {
    return this.isScrolling === 'smooth';
  }

  /** Whether the user prefers reduced motion and the instance honors it. */
  get prefersReducedMotion(): boolean {
    return !!this.options.respectReducedMotion && !!this.reducedMotionMediaQuery?.matches;
  }

  get className(): string {
    let className = 'lenis';
    if (this.options.autoToggle) className += ' lenis-autoToggle';
    if (this.isStopped) className += ' lenis-stopped';
    if (this.isLocked) className += ' lenis-locked';
    if (this.isScrolling) className += ' lenis-scrolling';
    if (this.isScrolling === 'smooth') className += ' lenis-smooth';
    return className;
  }

  private updateClassName(): void {
    this.cleanUpClassName();
    for (const c of this.className.split(' ')) this.rootElement.classList.add(c);
  }

  private cleanUpClassName(): void {
    for (const c of Array.from(this.rootElement.classList)) {
      if (c === 'lenis' || c.startsWith('lenis-')) this.rootElement.classList.remove(c);
    }
  }
}

export default Lenis;
