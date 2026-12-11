// Scroll snapping for a smooth scroll instance, with the API of lenis/snap
// 1.3: snap points from values and elements, mandatory, proximity and lock
// types. The algorithm follows Lenis (MIT, darkroom.engineering); see NOTICE.
// Imported on its own (`@krate/scroll/snap`), so pages without it ship none.

import type { EasingFunction, Lenis, VirtualScrollData } from './lenis.js';

export type SnapElementOptions = {
  /** 'start', 'center' or 'end', or several. @default ['start'] */
  align?: string | string[];
  /** Measure sticky ancestors as static. @default true */
  ignoreSticky?: boolean;
  /** Measure from offsetTop/offsetLeft, ignoring transforms. @default false */
  ignoreTransform?: boolean;
};

export type Rect = {
  top: number;
  left: number;
  width: number;
  height: number;
  x: number;
  y: number;
  bottom: number;
  right: number;
  element: HTMLElement;
};

export type SnapItem = { value: number };
export type OnSnapCallback = (item: SnapItem & { index?: number }) => void;

export type SnapOptions = {
  /** @default 'proximity' */
  type?: 'mandatory' | 'proximity' | 'lock';
  lerp?: number;
  easing?: EasingFunction;
  /** Snap animation duration in seconds. */
  duration?: number;
  /** How close (px, or % of the viewport) a snap point must be. Ignored for mandatory. @default '50%' */
  distanceThreshold?: number | `${number}%`;
  /** Wait this long (ms) after the last input before snapping. @default 500 */
  debounce?: number;
  onSnapStart?: OnSnapCallback;
  onSnapComplete?: OnSnapCallback;
};

type RequiredPick<T, F extends keyof T> = Omit<T, F> & Required<Pick<T, F>>;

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

function removeParentSticky(element: HTMLElement): void {
  if (getComputedStyle(element).position === 'sticky') {
    element.style.setProperty('position', 'static');
    element.dataset.sticky = 'true';
  }
  if (element.offsetParent) removeParentSticky(element.offsetParent as HTMLElement);
}

function addParentSticky(element: HTMLElement): void {
  if (element?.dataset?.sticky === 'true') {
    element.style.removeProperty('position');
    delete element.dataset.sticky;
  }
  if (element.offsetParent) addParentSticky(element.offsetParent as HTMLElement);
}

function offsetTop(element: HTMLElement, acc = 0): number {
  const top = acc + element.offsetTop;
  return element.offsetParent ? offsetTop(element.offsetParent as HTMLElement, top) : top;
}

function offsetLeft(element: HTMLElement, acc = 0): number {
  const left = acc + element.offsetLeft;
  return element.offsetParent ? offsetLeft(element.offsetParent as HTMLElement, left) : left;
}

function scrollTop(element: HTMLElement, acc = 0): number {
  const top = acc + element.scrollTop;
  return element.offsetParent ? scrollTop(element.offsetParent as HTMLElement, top) : top + window.scrollY;
}

function scrollLeft(element: HTMLElement, acc = 0): number {
  const left = acc + element.scrollLeft;
  return element.offsetParent ? scrollLeft(element.offsetParent as HTMLElement, left) : left + window.scrollX;
}

/** An element snap point, measured again when it or the page resizes. */
export class SnapElement {
  options: SnapElementOptions;
  align: string[];
  rect = {} as Rect;
  wrapperResizeObserver?: ResizeObserver;
  resizeObserver?: ResizeObserver;
  debouncedWrapperResize: () => void;

  constructor(
    public element: HTMLElement,
    { align = ['start'], ignoreSticky = true, ignoreTransform = false }: SnapElementOptions = {},
  ) {
    this.options = { align, ignoreSticky, ignoreTransform };
    this.align = [align].flat();
    this.debouncedWrapperResize = debounce(this.onWrapperResize, 500);
    if (typeof ResizeObserver !== 'undefined') {
      this.wrapperResizeObserver = new ResizeObserver(this.debouncedWrapperResize);
      this.wrapperResizeObserver.observe(document.body);
    }
    this.onWrapperResize();
    if (typeof ResizeObserver !== 'undefined') {
      this.resizeObserver = new ResizeObserver(this.onResize);
      this.resizeObserver.observe(this.element);
    }
    this.setRect({ width: this.element.offsetWidth, height: this.element.offsetHeight });
  }

  destroy(): void {
    this.wrapperResizeObserver?.disconnect();
    this.resizeObserver?.disconnect();
  }

  setRect({ top, left, width, height, element }: { top?: number; left?: number; width?: number; height?: number; element?: HTMLElement } = {}): void {
    top = top ?? this.rect.top;
    left = left ?? this.rect.left;
    width = width ?? this.rect.width;
    height = height ?? this.rect.height;
    element = element ?? this.rect.element;
    if (top === this.rect.top && left === this.rect.left && width === this.rect.width && height === this.rect.height && element === this.rect.element) return;
    this.rect.top = top;
    this.rect.y = top;
    this.rect.width = width;
    this.rect.height = height;
    this.rect.left = left;
    this.rect.x = left;
    this.rect.bottom = top + height;
    this.rect.right = left + width;
  }

  onWrapperResize = (): void => {
    let top: number;
    let left: number;
    if (this.options.ignoreSticky) removeParentSticky(this.element);
    if (this.options.ignoreTransform) {
      top = offsetTop(this.element);
      left = offsetLeft(this.element);
    } else {
      const rect = this.element.getBoundingClientRect();
      top = rect.top + scrollTop(this.element);
      left = rect.left + scrollLeft(this.element);
    }
    if (this.options.ignoreSticky) addParentSticky(this.element);
    this.setRect({ top, left });
  };

  onResize = ([entry]: ResizeObserverEntry[]): void => {
    const box = entry?.borderBoxSize?.[0];
    if (!box) return;
    this.setRect({ width: box.inlineSize, height: box.blockSize });
  };
}

let index = 0;
function uid(): number {
  return index++;
}

/** Snaps a smooth scroll instance to values and elements once input settles. */
export class Snap {
  options: RequiredPick<SnapOptions, 'type' | 'debounce'>;
  elements = new Map<number, SnapElement>();
  snaps = new Map<number, SnapItem>();
  viewport = { width: window.innerWidth, height: window.innerHeight };
  isStopped = false;
  onSnapDebounced: (e: VirtualScrollData) => void;
  currentSnapIndex?: number;

  constructor(
    private lenis: Lenis,
    { type = 'proximity', lerp, easing, duration, distanceThreshold = '50%', debounce: delay = 500, onSnapStart, onSnapComplete }: SnapOptions = {},
  ) {
    if (!window.lenis) window.lenis = {};
    window.lenis.snap = true;
    this.options = { type, lerp, easing, duration, distanceThreshold, debounce: delay, onSnapStart, onSnapComplete };
    this.onWindowResize();
    window.addEventListener('resize', this.onWindowResize);
    this.onSnapDebounced = debounce(this.onSnap, this.options.debounce);
    this.lenis.on('virtual-scroll', this.onSnapDebounced);
  }

  destroy(): void {
    this.lenis.off('virtual-scroll', this.onSnapDebounced);
    window.removeEventListener('resize', this.onWindowResize);
    this.elements.forEach((element) => element.destroy());
  }

  start(): void {
    this.isStopped = false;
  }

  stop(): void {
    this.isStopped = true;
  }

  /** Add a snap point at `value` px; returns its remover. */
  add(value: number): () => void {
    const id = uid();
    this.snaps.set(id, { value });
    return () => {
      this.snaps.delete(id);
    };
  }

  /** Add an element's start, center or end as snap points; returns its remover. */
  addElement(element: HTMLElement, options: SnapElementOptions = {}): () => void {
    const id = uid();
    this.elements.set(id, new SnapElement(element, options));
    return () => {
      this.elements.get(id)?.destroy();
      this.elements.delete(id);
    };
  }

  addElements(elements: Iterable<HTMLElement> | ArrayLike<HTMLElement>, options: SnapElementOptions = {}): () => void {
    const removers = Array.from(elements as ArrayLike<HTMLElement>).map((element) => this.addElement(element, options));
    return () => removers.forEach((remove) => remove());
  }

  private onWindowResize = (): void => {
    this.viewport.width = window.innerWidth;
    this.viewport.height = window.innerHeight;
  };

  /** Every snap point, sorted. */
  computeSnaps = (): SnapItem[] => {
    const { isHorizontal } = this.lenis;
    let snaps = [...this.snaps.values()];
    this.elements.forEach(({ rect, align }) => {
      let value: number | undefined;
      for (const a of align) {
        if (a === 'start') value = isHorizontal ? rect.left : rect.top;
        else if (a === 'center')
          value = isHorizontal ? rect.left + rect.width / 2 - this.viewport.width / 2 : rect.top + rect.height / 2 - this.viewport.height / 2;
        else if (a === 'end') value = isHorizontal ? rect.left + rect.width - this.viewport.width : rect.top + rect.height - this.viewport.height;
        if (typeof value === 'number') snaps.push({ value: Math.ceil(value) });
      }
    });
    snaps = snaps.sort((a, b) => Math.abs(a.value) - Math.abs(b.value));
    return snaps;
  };

  previous(): void {
    this.goTo((this.currentSnapIndex ?? 0) - 1);
  }

  next(): void {
    this.goTo((this.currentSnapIndex ?? 0) + 1);
  }

  goTo(index: number): void {
    const snaps = this.computeSnaps();
    if (snaps.length === 0) return;
    this.currentSnapIndex = Math.max(0, Math.min(index, snaps.length - 1));
    const snap = snaps[this.currentSnapIndex];
    if (snap === undefined) return;
    this.lenis.scrollTo(snap.value, {
      duration: this.options.duration,
      easing: this.options.easing,
      lerp: this.options.lerp,
      lock: this.options.type === 'lock',
      userData: { initiator: 'snap' },
      onStart: () => this.options.onSnapStart?.({ index: this.currentSnapIndex, ...snap }),
      onComplete: () => this.options.onSnapComplete?.({ index: this.currentSnapIndex, ...snap }),
    });
  }

  get distanceThreshold(): number {
    if (this.options.type === 'mandatory') return Number.POSITIVE_INFINITY;
    const axis = this.lenis.isHorizontal ? 'width' : 'height';
    const t = this.options.distanceThreshold;
    if (typeof t === 'string' && t.endsWith('%')) return (Number(t.replace('%', '')) / 100) * this.viewport[axis];
    if (typeof t === 'number') return t;
    return this.viewport[axis];
  }

  private onSnap = (e: VirtualScrollData): void => {
    if (this.isStopped) return;
    if (e.event.type === 'touchmove') return;
    if (this.options.type === 'lock' && this.lenis.userData?.initiator === 'snap') return;
    const delta = this.lenis.isHorizontal ? e.deltaX : e.deltaY;
    const scroll = Math.ceil(this.lenis.scroll + delta);
    const snaps = this.computeSnaps();
    if (snaps.length === 0) return;
    let snapIndex: number | undefined;
    let prevIndex = -1;
    for (let i = snaps.length - 1; i >= 0; i--) {
      if (snaps[i]!.value < scroll) {
        prevIndex = i;
        break;
      }
    }
    const nextIndex = snaps.findIndex(({ value }) => value > scroll);
    if (this.options.type === 'lock') {
      if (delta > 0) snapIndex = nextIndex;
      else if (delta < 0) snapIndex = prevIndex;
    } else {
      const prev = snaps[prevIndex];
      const toPrev = prev ? Math.abs(scroll - prev.value) : Number.POSITIVE_INFINITY;
      const next = snaps[nextIndex];
      const toNext = next ? Math.abs(scroll - next.value) : Number.POSITIVE_INFINITY;
      snapIndex = toPrev < toNext ? prevIndex : nextIndex;
    }
    if (snapIndex === undefined || snapIndex === -1) return;
    snapIndex = Math.max(0, Math.min(snapIndex, snaps.length - 1));
    const snap = snaps[snapIndex]!;
    if (Math.abs(scroll - snap.value) <= this.distanceThreshold) this.goTo(snapIndex);
  };

  /** Measure the element snap points again. */
  resize(): void {
    this.elements.forEach((element) => element.onWrapperResize());
  }
}

export default Snap;
