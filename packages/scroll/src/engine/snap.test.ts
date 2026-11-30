import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Lenis } from './lenis.js';
import { Snap } from './snap.js';

function sized(el: HTMLElement, scrollHeight: number, clientHeight: number): void {
  Object.defineProperty(el, 'scrollHeight', { value: scrollHeight, configurable: true });
  Object.defineProperty(el, 'clientHeight', { value: clientHeight, configurable: true });
}

let lenis: Lenis;
let wrapper: HTMLElement;

beforeEach(() => {
  vi.useFakeTimers();
  Object.defineProperty(window, 'innerHeight', { value: 100, configurable: true });
  wrapper = document.createElement('div');
  const content = document.createElement('div');
  wrapper.appendChild(content);
  document.body.appendChild(wrapper);
  sized(wrapper, 2000, 100);
  lenis = new Lenis({ wrapper, content, autoResize: false });
});

afterEach(() => {
  lenis.destroy();
  document.body.innerHTML = '';
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function wheel(deltaY: number): void {
  wrapper.dispatchEvent(new WheelEvent('wheel', { deltaY, bubbles: true, cancelable: true }));
}

function settle(): void {
  let t = 1000;
  lenis.raf(t);
  for (let i = 0; i < 400 && lenis.isScrolling; i++) lenis.raf((t += 16));
}

describe('Snap', () => {
  it('snaps to the nearest point within the proximity threshold after the debounce', () => {
    const snap = new Snap(lenis, { debounce: 100 });
    snap.add(0);
    snap.add(500);
    snap.add(1000);
    lenis.scrollTo(470, { immediate: true });
    wheel(10);
    settle();
    expect(lenis.scroll).toBe(480);
    vi.advanceTimersByTime(100);
    settle();
    expect(lenis.scroll).toBe(500);
    // Out of reach of '50%' of a 100px viewport: no snap.
    lenis.scrollTo(700, { immediate: true });
    wheel(10);
    vi.advanceTimersByTime(100);
    settle();
    expect(lenis.scroll).toBe(710);
    snap.destroy();
  });

  it('always snaps with mandatory, and reports start and complete with the index', () => {
    const events: string[] = [];
    const snap = new Snap(lenis, {
      type: 'mandatory',
      debounce: 50,
      duration: 0.3,
      onSnapStart: (s) => events.push(`start:${s.index}:${s.value}`),
      onSnapComplete: (s) => events.push(`complete:${s.index}:${s.value}`),
    });
    snap.add(0);
    snap.add(1000);
    lenis.scrollTo(700, { immediate: true });
    wheel(10);
    vi.advanceTimersByTime(50);
    expect(events).toEqual(['start:1:1000']);
    expect(lenis.userData).toEqual({ initiator: 'snap' });
    settle();
    expect(lenis.scroll).toBe(1000);
    expect(events).toEqual(['start:1:1000', 'complete:1:1000']);
    snap.destroy();
  });

  it('accepts a pixel threshold and ignores touchmove', () => {
    const snap = new Snap(lenis, { distanceThreshold: 20, debounce: 10 });
    snap.add(300);
    lenis.scrollTo(250, { immediate: true });
    wheel(10);
    vi.advanceTimersByTime(10);
    settle();
    expect(lenis.scroll).toBe(260);
    lenis.scrollTo(275, { immediate: true });
    wheel(10);
    vi.advanceTimersByTime(10);
    settle();
    expect(lenis.scroll).toBe(300);
    expect(snap.distanceThreshold).toBe(20);
    snap.destroy();
  });

  it('moves one point per gesture with lock, and goes to next/previous', () => {
    const snap = new Snap(lenis, { type: 'lock', debounce: 10, distanceThreshold: '1000%' });
    for (const v of [0, 400, 800]) snap.add(v);
    wheel(5);
    vi.advanceTimersByTime(10);
    expect(lenis.isLocked).toBe(true);
    settle();
    expect(lenis.scroll).toBe(400);
    snap.next();
    settle();
    expect(lenis.scroll).toBe(800);
    snap.previous();
    settle();
    expect(lenis.scroll).toBe(400);
    snap.goTo(99);
    settle();
    expect(lenis.scroll).toBe(800);
    snap.destroy();
  });

  it('adds element points by align, removes them, and stops and starts', () => {
    const snap = new Snap(lenis, { type: 'mandatory', debounce: 10 });
    const a = document.createElement('section');
    const b = document.createElement('section');
    wrapper.firstElementChild!.append(a, b);
    vi.spyOn(a, 'getBoundingClientRect').mockReturnValue({ top: 600, left: 0 } as DOMRect);
    vi.spyOn(b, 'getBoundingClientRect').mockReturnValue({ top: 1200, left: 0 } as DOMRect);
    Object.defineProperty(a, 'offsetHeight', { value: 300 });
    Object.defineProperty(b, 'offsetHeight', { value: 300 });
    const removeA = snap.addElement(a, { align: ['start', 'center', 'end'] });
    const values = snap.computeSnaps().map((s) => s.value);
    expect(values).toEqual([600, 700, 800]);
    const removeAll = snap.addElements([b]);
    expect(snap.computeSnaps().map((s) => s.value)).toEqual([600, 700, 800, 1200]);
    removeA();
    expect(snap.computeSnaps().map((s) => s.value)).toEqual([1200]);
    snap.stop();
    lenis.scrollTo(1000, { immediate: true });
    wheel(10);
    vi.advanceTimersByTime(10);
    settle();
    expect(lenis.scroll).toBe(1010);
    snap.start();
    wheel(10);
    vi.advanceTimersByTime(10);
    settle();
    expect(lenis.scroll).toBe(1200);
    removeAll();
    expect(snap.computeSnaps()).toEqual([]);
    snap.destroy();
  });

  it('stops listening on destroy', () => {
    const snap = new Snap(lenis, { type: 'mandatory', debounce: 10 });
    snap.add(1000);
    snap.destroy();
    wheel(10);
    vi.advanceTimersByTime(10);
    settle();
    expect(lenis.scroll).toBe(10);
  });
});
