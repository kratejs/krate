import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Animate, Lenis, damp, defaultEasing, deltaMultiplier, modulo, type VirtualScrollData } from './index.js';
import { pageScroller } from './router.js';

const flushFrames = (globalThis as unknown as { flushFrames: (t: number) => void }).flushFrames;

// happy-dom has no layout: give an element a scroll size.
function sized(el: HTMLElement, scrollHeight: number, clientHeight: number, scrollWidth = clientHeight, clientWidth = clientHeight): HTMLElement {
  Object.defineProperty(el, 'scrollHeight', { value: scrollHeight, configurable: true });
  Object.defineProperty(el, 'clientHeight', { value: clientHeight, configurable: true });
  Object.defineProperty(el, 'scrollWidth', { value: scrollWidth, configurable: true });
  Object.defineProperty(el, 'clientWidth', { value: clientWidth, configurable: true });
  return el;
}

function setup(html = '', opts: ConstructorParameters<typeof Lenis>[0] = {}): { lenis: Lenis; wrapper: HTMLElement; content: HTMLElement } {
  const wrapper = document.createElement('div');
  wrapper.id = 'wrapper';
  const content = document.createElement('div');
  content.innerHTML = html;
  wrapper.appendChild(content);
  document.body.appendChild(wrapper);
  sized(wrapper, 1100, 100, 1100, 100);
  const lenis = new Lenis({ wrapper, content, autoResize: false, ...opts });
  return { lenis, wrapper, content };
}

// Advance `lenis` frame by frame (16ms) until it stops, returning the scroll values seen.
function run(lenis: Lenis, max = 600): number[] {
  const seen: number[] = [];
  let t = lenis.time || 1000;
  lenis.raf(t);
  for (let i = 0; i < max; i++) {
    t += 16;
    lenis.raf(t);
    seen.push(lenis.animatedScroll);
    if (!lenis.isScrolling) break;
  }
  return seen;
}

function wheel(target: EventTarget, deltaY: number, init: WheelEventInit = {}): WheelEvent {
  const e = new WheelEvent('wheel', { deltaY, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(e);
  return e;
}

function touch(target: EventTarget, type: 'touchstart' | 'touchmove' | 'touchend', x: number, y: number): TouchEvent {
  const e = new TouchEvent(type, { bubbles: true, cancelable: true });
  Object.defineProperty(e, 'targetTouches', { value: type === 'touchend' ? [] : [{ clientX: x, clientY: y }] });
  Object.defineProperty(e, 'changedTouches', { value: [{ clientX: x, clientY: y }] });
  target.dispatchEvent(e);
  return e;
}

let instances: Lenis[] = [];
const created = (l: Lenis) => (instances.push(l), l);

beforeEach(() => {
  instances = [];
});

afterEach(() => {
  for (const l of instances) l.destroy();
  document.body.innerHTML = '';
  document.documentElement.className = '';
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe('animation math', () => {
  it('lerps frame-rate independently and settles within half a pixel', () => {
    const a = new Animate();
    a.fromTo(0, 100, { lerp: 0.1 });
    a.advance(1 / 60);
    expect(a.value).toBeCloseTo(100 * (1 - Math.exp(-6 / 60)), 6);
    expect(damp(0, 100, 6, 1 / 60)).toBeCloseTo(a.value, 6);
    // Two half frames land where one frame does.
    const b = new Animate();
    b.fromTo(0, 100, { lerp: 0.1 });
    b.advance(1 / 120);
    b.advance(1 / 120);
    expect(b.value).toBeCloseTo(a.value, 6);
    let done = false;
    a.onUpdate = (_, completed) => (done = completed);
    for (let i = 0; i < 200 && !done; i++) a.advance(1 / 60);
    expect(done).toBe(true);
    expect(a.value).toBe(100);
    expect(a.isRunning).toBe(false);
  });

  it('animates by duration and easing', () => {
    const a = new Animate();
    const updates: Array<[number, boolean]> = [];
    a.fromTo(100, 200, { duration: 1, easing: (t) => t, onUpdate: (v, c) => updates.push([v, c]) });
    a.advance(0.25);
    a.advance(0.25);
    a.advance(0.6);
    expect(updates).toEqual([
      [125, false],
      [150, false],
      [200, true],
    ]);
  });

  it('has Lenis default easing, wheel delta units and modulo', () => {
    expect(defaultEasing(0)).toBeCloseTo(0.001, 6);
    expect(defaultEasing(0.5)).toBeCloseTo(1.001 - 2 ** -5, 6);
    expect(defaultEasing(1)).toBe(1);
    expect(deltaMultiplier(0, 800)).toBe(1);
    expect(deltaMultiplier(1, 800)).toBeCloseTo(100 / 6, 6);
    expect(deltaMultiplier(2, 800)).toBe(800);
    expect(modulo(-10, 100)).toBe(90);
  });

  it('pairs duration and easing as Lenis does', () => {
    const { lenis: a } = setup('', { duration: 2 });
    created(a);
    expect(a.options.easing).toBe(defaultEasing);
    const { lenis: b } = setup('', { easing: (t) => t });
    created(b);
    expect(b.options.duration).toBe(1);
  });
});

describe('scrollTo', () => {
  it('animates over several frames, emits scroll events and settles', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    const order: string[] = [];
    lenis.on('scroll', (l) => order.push(`scroll:${l.isScrolling}`));
    lenis.scrollTo(500, { onStart: () => order.push('start'), onComplete: () => order.push('complete') });
    expect(order).toEqual(['start']);
    expect(wrapper.classList.contains('lenis-smooth')).toBe(true);
    const seen = run(lenis);
    expect(seen.length).toBeGreaterThan(10);
    for (let i = 1; i < seen.length; i++) expect(seen[i]!).toBeGreaterThanOrEqual(seen[i - 1]!);
    expect(lenis.animatedScroll).toBe(500);
    expect(wrapper.scrollTop).toBe(500);
    expect(lenis.isScrolling).toBe(false);
    expect(order.at(-2)).toBe('scroll:false');
    expect(order.at(-1)).toBe('complete');
    expect(order.filter((o) => o === 'scroll:smooth').length).toBeGreaterThanOrEqual(seen.length - 1);
  });

  it('marks smooth scrolling with classes and velocity/direction', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    lenis.scrollTo(300);
    lenis.raf(1000);
    lenis.raf(1016);
    expect(lenis.isScrolling).toBe('smooth');
    expect(lenis.isSmooth).toBe(true);
    expect(wrapper.className).toBe('lenis lenis-scrolling lenis-smooth');
    expect(lenis.velocity).toBeGreaterThan(0);
    expect(lenis.direction).toBe(1);
    run(lenis);
    expect(wrapper.className).toBe('lenis');
  });

  it('jumps with immediate and completes synchronously', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    const onComplete = vi.fn();
    const scrolls: number[] = [];
    lenis.on('scroll', (l) => scrolls.push(l.scroll));
    lenis.scrollTo(250, { immediate: true, onComplete });
    expect(wrapper.scrollTop).toBe(250);
    expect(lenis.targetScroll).toBe(250);
    expect(onComplete).toHaveBeenCalledOnce();
    expect(scrolls).toEqual([250]);
    expect(lenis.isScrolling).toBe(false);
  });

  it('resolves keyword, selector, hash and element targets, with offset and clamping', () => {
    const { lenis, wrapper } = setup('<section id="a"></section><section class="b"></section>');
    created(lenis);
    const a = wrapper.querySelector('#a') as HTMLElement;
    const b = wrapper.querySelector('.b') as HTMLElement;
    vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue({ top: 0, left: 0 } as DOMRect);
    vi.spyOn(a, 'getBoundingClientRect').mockImplementation(() => ({ top: 400 - wrapper.scrollTop, left: 0 }) as DOMRect);
    vi.spyOn(b, 'getBoundingClientRect').mockImplementation(() => ({ top: 700 - wrapper.scrollTop, left: 0 }) as DOMRect);
    const at = (target: Parameters<Lenis['scrollTo']>[0], offset = 0) => {
      lenis.scrollTo(target, { immediate: true, offset });
      return lenis.scroll;
    };
    expect(at('#a')).toBe(400);
    expect(at('.b')).toBe(700);
    expect(at(a, -50)).toBe(350);
    expect(at('top')).toBe(0);
    expect(at('bottom')).toBe(1000);
    expect(at('start')).toBe(0);
    expect(at('end')).toBe(1000);
    expect(at(5000)).toBe(1000);
    expect(at(-20)).toBe(0);
    expect(at('#top')).toBe(0);
    expect(at('#')).toBe(0);
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    at('#missing');
    expect(warn).toHaveBeenCalledWith('Lenis: Target not found', '#missing');
  });

  it('honors scroll-margin on the target', () => {
    const { lenis, wrapper } = setup('<section id="m" style="scroll-margin-top: 30px"></section>');
    created(lenis);
    const m = wrapper.querySelector('#m') as HTMLElement;
    vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue({ top: 0, left: 0 } as DOMRect);
    vi.spyOn(m, 'getBoundingClientRect').mockReturnValue({ top: 200, left: 0 } as DOMRect);
    lenis.scrollTo(m, { immediate: true });
    expect(lenis.scroll).toBe(170);
  });

  it('calls onStart and onComplete at once when already at the target', () => {
    const { lenis } = setup();
    created(lenis);
    const calls: string[] = [];
    lenis.scrollTo(0, { onStart: () => calls.push('start'), onComplete: () => calls.push('complete') });
    expect(calls).toEqual(['start', 'complete']);
  });

  it('locks user input and other scrolls until done; force overrides', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    lenis.scrollTo(600, { lock: true, duration: 0.5 });
    expect(lenis.isLocked).toBe(true);
    expect(wrapper.classList.contains('lenis-locked')).toBe(true);
    lenis.scrollTo(100);
    const w = wheel(wrapper, 100);
    expect(w.defaultPrevented).toBe(true);
    run(lenis);
    expect(lenis.scroll).toBe(600);
    expect(lenis.isLocked).toBe(false);
    lenis.scrollTo(200, { lock: true, duration: 0.5 });
    lenis.scrollTo(50, { immediate: true, force: true });
    expect(lenis.scroll).toBe(50);
  });

  it('passes userData through the scroll events of that scroll', () => {
    const { lenis } = setup();
    created(lenis);
    const seen: unknown[] = [];
    lenis.on('scroll', (l) => seen.push(l.userData.from));
    lenis.scrollTo(100, { userData: { from: 'test' }, duration: 0.1 });
    run(lenis);
    expect(seen.slice(0, -1).every((v) => v === 'test')).toBe(true);
    expect(lenis.userData).toEqual({});
  });

  it('is instant under prefers-reduced-motion', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true } as MediaQueryList);
    const { lenis, wrapper } = setup();
    created(lenis);
    expect(lenis.prefersReducedMotion).toBe(true);
    lenis.scrollTo(400);
    expect(wrapper.scrollTop).toBe(400);
    // Wheel input uses lerp 1 and no duration.
    wheel(wrapper, 100);
    expect(run(lenis).length).toBeLessThan(10);
    expect(lenis.scroll).toBe(500);
    const { lenis: off } = setup('', { respectReducedMotion: false });
    created(off);
    expect(off.prefersReducedMotion).toBe(false);
  });
});

describe('virtual scroll', () => {
  it('turns wheel deltas into a smooth scroll, with deltaMode and wheelMultiplier', () => {
    const { lenis, wrapper } = setup('', { wheelMultiplier: 2 });
    created(lenis);
    const e = wheel(wrapper, 50);
    expect(e.defaultPrevented).toBe(true);
    expect(lenis.targetScroll).toBe(100);
    wheel(wrapper, 3, { deltaMode: 1 });
    expect(lenis.targetScroll).toBeCloseTo(100 + 3 * (100 / 6) * 2, 6);
    const frames = run(lenis);
    expect(frames.length).toBeGreaterThan(5);
    expect(lenis.scroll).toBeCloseTo(200, 6);
  });

  it('emits virtual-scroll with the deltas and the event, and options.virtualScroll can veto', () => {
    let veto = false;
    const { lenis, wrapper } = setup('', { virtualScroll: (d) => (d.deltaY === 13 ? !veto : true) });
    created(lenis);
    const seen: VirtualScrollData[] = [];
    const off = lenis.on('virtual-scroll', (d) => seen.push(d));
    wheel(wrapper, 13);
    expect(seen).toHaveLength(1);
    expect(seen[0]!.deltaY).toBe(13);
    expect(seen[0]!.event.type).toBe('wheel');
    veto = true;
    const e = wheel(wrapper, 13);
    expect(seen).toHaveLength(1);
    expect(e.defaultPrevented).toBe(false);
    off();
    wheel(wrapper, 10);
    expect(seen).toHaveLength(1);
    expect(lenis.targetScroll).toBe(23);
  });

  it('ignores pinch zoom (ctrl+wheel) and horizontal wheel on a vertical instance', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    const pinch = new WheelEvent('wheel', { deltaY: 40, bubbles: true, cancelable: true });
    Object.defineProperty(pinch, 'ctrlKey', { value: true });
    wrapper.dispatchEvent(pinch);
    expect(pinch.defaultPrevented).toBe(false);
    expect(wheel(wrapper, 0, { deltaX: 40 }).defaultPrevented).toBe(false);
    expect(lenis.targetScroll).toBe(0);
  });

  it('leaves touch native by default and smooths it with syncTouch and touchMultiplier', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    touch(wrapper, 'touchstart', 0, 300);
    const move = touch(wrapper, 'touchmove', 0, 250);
    expect(move.defaultPrevented).toBe(false);
    expect(lenis.isScrolling).toBe('native');
    expect(lenis.isTouching).toBe(true);
    touch(wrapper, 'touchend', 0, 250);
    expect(lenis.isTouching).toBe(false);

    const { lenis: sync, wrapper: w2 } = setup('', { syncTouch: true, touchMultiplier: 2 });
    created(sync);
    touch(w2, 'touchstart', 0, 300);
    const m2 = touch(w2, 'touchmove', 0, 260);
    expect(m2.defaultPrevented).toBe(true);
    expect(sync.targetScroll).toBe(80);
    // lerp 1 while the finger is down.
    sync.raf(1000);
    sync.raf(1016);
    expect(sync.scroll).toBeGreaterThan(40);
    const v = sync.velocity;
    touch(w2, 'touchend', 0, 260);
    // Inertia: velocity ** touchInertiaExponent past the release point.
    expect(sync.targetScroll).toBeCloseTo(80 + v ** 1.7, 6);
    run(sync);
    expect(sync.scroll).toBeCloseTo(80 + v ** 1.7, 6);
  });

  it('lets data-lenis-prevent, its wheel/touch/axis variants and options.prevent scroll natively', () => {
    const { lenis, wrapper } = setup(
      '<div data-lenis-prevent><p id="p"></p></div><div data-lenis-prevent-wheel id="pw"></div><div data-lenis-prevent-touch id="pt"></div><div data-lenis-prevent-vertical id="pv"></div><div data-lenis-prevent-horizontal id="ph"></div><div class="mine" id="mine"></div>',
      { prevent: (node) => node.classList.contains('mine'), syncTouch: true },
    );
    created(lenis);
    const q = (s: string) => wrapper.querySelector(s)!;
    expect(wheel(q('#p'), 50).defaultPrevented).toBe(false);
    expect(wheel(q('#pw'), 50).defaultPrevented).toBe(false);
    expect(wheel(q('#pv'), 50).defaultPrevented).toBe(false);
    expect(wheel(q('#mine'), 50).defaultPrevented).toBe(false);
    expect(lenis.targetScroll).toBe(0);
    // Wheel-only and horizontal-only prevention do not cover these.
    expect(wheel(q('#pt'), 50).defaultPrevented).toBe(true);
    expect(wheel(q('#ph'), 50).defaultPrevented).toBe(true);
    expect(lenis.targetScroll).toBe(100);
    touch(q('#pt'), 'touchstart', 0, 100);
    expect(touch(q('#pt'), 'touchmove', 0, 50).defaultPrevented).toBe(false);
    touch(q('#pw'), 'touchstart', 0, 100);
    expect(touch(q('#pw'), 'touchmove', 0, 50).defaultPrevented).toBe(true);
  });

  it('lets a scrollable nested element scroll with allowNestedScroll', () => {
    const { lenis, wrapper } = setup('<div id="inner" style="overflow-y: auto"><p id="deep"></p></div>', { allowNestedScroll: true });
    created(lenis);
    const inner = sized(wrapper.querySelector('#inner') as HTMLElement, 500, 100);
    inner.scrollTop = 50;
    expect(wheel(wrapper.querySelector('#deep')!, 30).defaultPrevented).toBe(false);
    expect(lenis.targetScroll).toBe(0);
    // Without the option the nested element is not detected.
    const { lenis: off, wrapper: w2 } = setup('<div id="inner2" style="overflow-y: auto"></div>');
    created(off);
    sized(w2.querySelector('#inner2') as HTMLElement, 500, 100);
    expect(wheel(w2.querySelector('#inner2')!, 30).defaultPrevented).toBe(true);
  });

  it('adopts a nested scroller with allowNestedScroll: smooth', () => {
    const { lenis, wrapper } = setup('<div id="inner" style="overflow-y: auto"><div></div></div>', { allowNestedScroll: 'smooth' });
    created(lenis);
    const inner = sized(wrapper.querySelector('#inner') as HTMLElement, 500, 100);
    inner.scrollTop = 50;
    wheel(inner, 30);
    const child = Lenis.get(inner);
    expect(child).toBeInstanceOf(Lenis);
    expect(child!.targetScroll).toBe(80);
    expect(lenis.targetScroll).toBe(0);
    lenis.destroy();
    expect(Lenis.get(inner)).toBeUndefined();
  });

  it('turns off wheel smoothing with smoothWheel: false', () => {
    const { lenis, wrapper } = setup('', { smoothWheel: false });
    created(lenis);
    expect(wheel(wrapper, 50).defaultPrevented).toBe(false);
    expect(lenis.isScrolling).toBe('native');
  });
});

describe('native scroll, stop/start, resize', () => {
  it('follows native scrolling and settles 400ms after it', () => {
    vi.useFakeTimers();
    const { lenis, wrapper } = setup();
    created(lenis);
    wrapper.scrollTop = 120;
    wrapper.dispatchEvent(new Event('scroll'));
    expect(lenis.isScrolling).toBe('native');
    expect(lenis.scroll).toBe(120);
    expect(lenis.velocity).toBe(120);
    expect(wrapper.classList.contains('lenis-scrolling')).toBe(true);
    vi.advanceTimersByTime(400);
    expect(lenis.isScrolling).toBe(false);
    expect(lenis.velocity).toBe(0);
  });

  it('stops and starts with the lenis-stopped class and ignores input while stopped', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    const events: boolean[] = [];
    lenis.on('scroll', (l) => events.push(l.isStopped));
    lenis.stop();
    expect(lenis.isStopped).toBe(true);
    expect(wrapper.classList.contains('lenis-stopped')).toBe(true);
    expect(wheel(wrapper, 100).defaultPrevented).toBe(true);
    lenis.scrollTo(300);
    expect(lenis.targetScroll).toBe(0);
    lenis.start();
    expect(wrapper.classList.contains('lenis-stopped')).toBe(false);
    expect(events).toEqual([true, false]);
  });

  it('toggles with the overflow style under autoToggle', () => {
    const { lenis, wrapper } = setup('', { autoToggle: true });
    created(lenis);
    expect(wrapper.classList.contains('lenis-autoToggle')).toBe(true);
    lenis.stop();
    expect(wrapper.style.overflow).toBe('clip');
    // happy-dom does not expand the overflow shorthand.
    vi.spyOn(window, 'getComputedStyle').mockImplementation(
      () => ({ getPropertyValue: () => wrapper.style.overflow || 'visible' }) as unknown as CSSStyleDeclaration,
    );
    const end = new Event('transitionend') as TransitionEvent;
    Object.defineProperty(end, 'propertyName', { value: 'overflow' });
    wrapper.dispatchEvent(end);
    expect(lenis.isStopped).toBe(true);
    lenis.start();
    wrapper.dispatchEvent(end);
    expect(lenis.isStopped).toBe(false);
  });

  it('measures the limit again on resize, or on every read with naiveDimensions', () => {
    const { lenis, wrapper } = setup();
    created(lenis);
    expect(lenis.limit).toBe(1000);
    sized(wrapper, 2100, 100);
    expect(lenis.limit).toBe(1000);
    const scrolls: number[] = [];
    lenis.on('scroll', () => scrolls.push(lenis.limit));
    lenis.resize();
    expect(lenis.limit).toBe(2000);
    expect(scrolls).toEqual([2000]);
    const { lenis: naive, wrapper: w2 } = setup('', { naiveDimensions: true });
    created(naive);
    sized(w2, 600, 100);
    expect(naive.limit).toBe(500);
    expect(naive.progress).toBe(0);
  });

  it('wraps around in infinite mode', () => {
    const { lenis } = setup('', { infinite: true });
    created(lenis);
    lenis.scrollTo(1300, { immediate: true });
    expect(lenis.animatedScroll).toBe(300);
    const seen: number[] = [];
    lenis.on('scroll', (l) => seen.push(l.animatedScroll));
    lenis.scrollTo(900, { immediate: true });
    // Programmatic scrolls take the shorter way round (300 to -100), then
    // sync to the native position.
    expect(lenis.animatedScroll).toBe(900);
    expect(lenis.scroll).toBe(900);
    expect(lenis.progress).toBe(0.9);
    lenis.scrollTo(100, { duration: 1 });
    run(lenis);
    expect(Math.max(...seen.slice(1))).toBeGreaterThan(1000);
  });

  it('scrolls horizontally with orientation horizontal (gestures default to both)', () => {
    const { lenis, wrapper } = setup('', { orientation: 'horizontal' });
    created(lenis);
    expect(lenis.isHorizontal).toBe(true);
    expect(lenis.options.gestureOrientation).toBe('both');
    wheel(wrapper, 40);
    wheel(wrapper, 0, { deltaX: 60 });
    expect(lenis.targetScroll).toBe(100);
    run(lenis);
    expect(wrapper.scrollLeft).toBe(100);
    expect(wrapper.scrollTop).toBe(0);
  });

  it('runs its own frame loop with autoRaf', () => {
    const { lenis, wrapper } = setup('', { autoRaf: true });
    created(lenis);
    lenis.scrollTo(200, { duration: 0.1, easing: (t) => t });
    let t = 1000;
    for (let i = 0; i < 20; i++) flushFrames((t += 16));
    expect(wrapper.scrollTop).toBe(200);
    lenis.destroy();
    flushFrames(t + 16);
  });

  it('cleans up classes, listeners and the registry on destroy', () => {
    const { lenis, wrapper } = setup();
    expect(Lenis.get(wrapper)).toBe(lenis);
    lenis.destroy();
    expect(wrapper.className).toBe('');
    expect(Lenis.get(wrapper)).toBeUndefined();
    expect(wheel(wrapper, 100).defaultPrevented).toBe(false);
  });
});

describe('the window instance', () => {
  beforeEach(() => {
    sized(document.documentElement, 3000, 600);
    Object.defineProperty(window, 'innerHeight', { value: 600, configurable: true });
    window.scrollTo(0, 0);
  });

  it('puts the classes on <html> and registers as the router scroller', () => {
    const lenis = created(new Lenis({ autoResize: false }));
    expect(lenis.rootElement).toBe(document.documentElement);
    expect(document.documentElement.classList.contains('lenis')).toBe(true);
    expect(lenis.limit).toBe(2400);
    expect(Lenis.get(document.documentElement)).toBe(lenis);
    const s = pageScroller();
    expect(s).toBeDefined();
    lenis.scrollTo(800, { duration: 1 });
    // A restore or a new page is instant and stops the animation.
    s!.scrollTo(300, 'restore');
    expect(window.scrollY).toBe(300);
    expect(lenis.isScrolling).toBe(false);
    s!.scrollTo(0, 'top');
    expect(window.scrollY).toBe(0);
    lenis.stop();
    s!.scrollTo(100, 'restore');
    expect(window.scrollY).toBe(100);
    lenis.start();
    lenis.destroy();
    expect(pageScroller()).toBeUndefined();
  });

  it('scrolls to hash targets smoothly only with anchors', () => {
    const el = document.createElement('h2');
    el.id = 'x';
    document.body.appendChild(el);
    vi.spyOn(el, 'getBoundingClientRect').mockImplementation(() => ({ top: 1000 - window.scrollY, left: 0 }) as DOMRect);
    const plain = created(new Lenis({ autoResize: false }));
    pageScroller()!.scrollTo(el, 'hash');
    expect(window.scrollY).toBe(1000);
    plain.destroy();
    window.scrollTo(0, 0);
    const smooth = created(new Lenis({ autoResize: false, anchors: { offset: -100 } }));
    pageScroller()!.scrollTo(el, 'hash');
    expect(smooth.isScrolling).toBe('smooth');
    run(smooth);
    expect(window.scrollY).toBe(900);
  });

  it('scrolls same-page anchor links with anchors and stops inertia on navigation links', () => {
    const lenis = created(new Lenis({ autoResize: false, anchors: true, stopInertiaOnNavigate: true }));
    document.body.innerHTML = '<a id="hash" href="#sec">s</a><a id="other" href="/elsewhere">o</a><section id="sec"></section>';
    const sec = document.getElementById('sec')!;
    vi.spyOn(sec, 'getBoundingClientRect').mockImplementation(() => ({ top: 1500 - window.scrollY, left: 0 }) as DOMRect);
    const prevent = (e: Event) => e.preventDefault();
    document.addEventListener('click', prevent);
    document.getElementById('hash')!.click();
    lenis.raf(5000);
    lenis.raf(5016);
    expect(lenis.isScrolling).toBe('smooth');
    expect(window.scrollY).toBeGreaterThan(0);
    document.getElementById('other')!.click();
    expect(lenis.isScrolling).toBe(false);
    expect(lenis.velocity).toBe(0);
    document.removeEventListener('click', prevent);
  });
});
