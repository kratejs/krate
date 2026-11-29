import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { flushFrame, frameData } from './frameloop.js';
import { __kmRef, flushMotionMounts } from './krate.js';
import { layoutDidUpdate, layoutFeatures, layoutWillUpdate } from './layout.js';
import { MotionGlobalConfig } from './utils.js';
import { nodeStore } from './node.js';

let now = 0;
const settle = async (): Promise<void> => {
  for (let i = 0; i < 30; i++) await Promise.resolve();
};
async function advance(ms: number): Promise<void> {
  const end = now + ms;
  while (now < end) {
    now = Math.min(end, now + 1000 / 60);
    flushFrame(now);
    await settle();
  }
}

beforeEach(() => {
  MotionGlobalConfig.useManualTiming = true;
  now = 0;
  frameData.timestamp = 0;
  flushFrame(0);
});
afterEach(() => {
  MotionGlobalConfig.useManualTiming = false;
  document.body.innerHTML = '';
});

/** A fake layout: the element's box is `box` (with transforms off, as measured). */
function layoutBox(el: HTMLElement, box: { left: number; top: number; width: number; height: number }): void {
  el.getBoundingClientRect = () => ({ left: box.left, top: box.top, right: box.left + box.width, bottom: box.top + box.height, width: box.width, height: box.height, x: box.left, y: box.top, toJSON() {} }) as DOMRect;
}

function parseProjection(t: string): { tx: number; ty: number; sx: number; sy: number } {
  const tr = /translate3d\((-?[\d.e-]+)px, (-?[\d.e-]+)px/.exec(t);
  const sc = /scale\((-?[\d.e-]+)(?:, (-?[\d.e-]+))?\)/.exec(t);
  return {
    tx: tr ? parseFloat(tr[1]) : 0,
    ty: tr ? parseFloat(tr[2]) : 0,
    sx: sc ? parseFloat(sc[1]) : 1,
    sy: sc ? parseFloat(sc[2] ?? sc[1]) : 1,
  };
}

describe('layout projection', () => {
  it('draws the element in its old box and eases the transform to none', async () => {
    const el = document.createElement('div');
    document.body.appendChild(el);
    const box = { left: 0, top: 0, width: 100, height: 50 };
    layoutBox(el, box);
    __kmRef(() => ({ layout: true, transition: { duration: 0.2, ease: 'linear' } }), undefined, undefined, 'div', [layoutFeatures])(el);
    flushMotionMounts();
    await advance(17);
    layoutWillUpdate();
    box.left = 200;
    box.width = 200;
    layoutDidUpdate();
    await advance(17);
    let p = parseProjection(el.style.transform);
    // Starts close to the old box: center 50 (new center 300), width 100 (new 200).
    expect(p.tx).toBeLessThan(-200);
    expect(p.sx).toBeLessThan(0.6);
    await advance(100);
    p = parseProjection(el.style.transform);
    expect(p.tx).toBeGreaterThan(-200);
    expect(p.tx).toBeLessThan(0);
    await advance(200);
    expect(el.style.transform).toBe('none');
  });

  it('corrects border-radius for the scale while it animates', async () => {
    const el = document.createElement('div');
    document.body.appendChild(el);
    el.style.borderRadius = '10px';
    const box = { left: 0, top: 0, width: 100, height: 100 };
    layoutBox(el, box);
    __kmRef(() => ({ layout: true, style: { borderRadius: 10 }, transition: { duration: 0.2, ease: 'linear' } }), undefined, undefined, 'div', [layoutFeatures])(el);
    flushMotionMounts();
    await advance(17);
    layoutWillUpdate();
    box.width = 200;
    layoutDidUpdate();
    await advance(17);
    // The visual box is ~100 wide: 10px is ~10% of it horizontally. (Read
    // from a plain style object: the DOM emulation rejects the slash form.)
    const style: Record<string, string> = {};
    nodeStore.get(el)!.projection.applyProjectionStyles(style);
    expect(style.borderRadius).toMatch(/^(9|10|11)(\.\d+)?% \/ (9|10|11)(\.\d+)?%$/);
  });

  it('a nested layout element counters its parent scale', async () => {
    const parent = document.createElement('div');
    const child = document.createElement('div');
    parent.appendChild(child);
    document.body.appendChild(parent);
    const pbox = { left: 0, top: 0, width: 100, height: 100 };
    const cbox = { left: 0, top: 0, width: 50, height: 50 };
    layoutBox(parent, pbox);
    layoutBox(child, cbox);
    __kmRef(() => ({ layout: true, transition: { duration: 0.2, ease: 'linear' } }), undefined, undefined, 'div', [layoutFeatures])(parent);
    __kmRef(() => ({ layout: true, transition: { duration: 0.2, ease: 'linear' } }), undefined, undefined, 'div', [layoutFeatures])(child);
    flushMotionMounts();
    await advance(17);
    layoutWillUpdate();
    pbox.width = 200;
    layoutDidUpdate();
    await advance(17);
    const pp = parseProjection(parent.style.transform);
    const cp = parseProjection(child.style.transform);
    expect(pp.sx).toBeLessThan(0.6);
    // The child did not move or resize: its scale undoes the parent's.
    expect(cp.sx * pp.sx).toBeCloseTo(1, 1);
  });

  it('starts a layoutId element from the box of the one it replaces', async () => {
    const a = document.createElement('div');
    document.body.appendChild(a);
    layoutBox(a, { left: 0, top: 0, width: 80, height: 4 });
    const cleanup = __kmRef(() => ({ layoutId: 'underline', transition: { duration: 0.2, ease: 'linear' } }), undefined, undefined, 'div', [layoutFeatures])(a);
    flushMotionMounts();
    await advance(17);
    layoutWillUpdate();
    a.remove();
    (cleanup as () => void)();
    const b = document.createElement('div');
    document.body.appendChild(b);
    layoutBox(b, { left: 200, top: 0, width: 80, height: 4 });
    __kmRef(() => ({ layoutId: 'underline', transition: { duration: 0.2, ease: 'linear' } }), undefined, undefined, 'div', [layoutFeatures])(b);
    layoutDidUpdate();
    flushMotionMounts();
    await advance(17);
    expect(parseProjection(b.style.transform).tx).toBeLessThan(-150);
    await advance(300);
    expect(b.style.transform).toBe('none');
  });
});
