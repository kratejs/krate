import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushFrame, frameData } from './frameloop.js';
import { __kmRef, flushMotionMounts } from './krate.js';
import { applyConstraints, calcOrigin, calcViewportAxisConstraints, createDragControls, dragFeatures, resolveDragElastic } from './drag.js';
import { MotionGlobalConfig } from './utils.js';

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

function rect(el: Element, r: { left: number; top: number; width: number; height: number }): void {
  (el as HTMLElement).getBoundingClientRect = () => {
    const t = (el as HTMLElement).style.transform;
    const m = /translateX\((-?[\d.]+)px\)/.exec(t);
    const n = /translateY\((-?[\d.]+)px\)/.exec(t);
    const dx = m ? parseFloat(m[1]) : 0;
    const dy = n ? parseFloat(n[1]) : 0;
    return { left: r.left + dx, top: r.top + dy, right: r.left + r.width + dx, bottom: r.top + r.height + dy, width: r.width, height: r.height, x: r.left + dx, y: r.top + dy, toJSON() {} } as DOMRect;
  };
}

const pointer = (type: string, x: number, y: number): PointerEvent => new PointerEvent(type, { pointerType: 'mouse', isPrimary: true, button: 0, bubbles: true, clientX: x, clientY: y, pageX: x, pageY: y } as PointerEventInit);

describe('drag constraints', () => {
  it('applies hard and elastic limits', () => {
    expect(applyConstraints(150, { min: 0, max: 100 })).toBe(100);
    expect(applyConstraints(-20, { min: 0, max: 100 })).toBe(0);
    expect(applyConstraints(150, { min: 0, max: 100 }, { min: 0.5, max: 0.5 })).toBe(125);
    expect(applyConstraints(50, { min: 0, max: 100 }, { min: 0.5, max: 0.5 })).toBe(50);
    expect(resolveDragElastic(false)).toEqual({ x: { min: 0, max: 0 }, y: { min: 0, max: 0 } });
    expect(resolveDragElastic(true)).toEqual({ x: { min: 0.35, max: 0.35 }, y: { min: 0.35, max: 0.35 } });
    expect(resolveDragElastic({ top: 0.2, right: 1 })).toEqual({ x: { min: 0, max: 1 }, y: { min: 0.2, max: 0 } });
  });

  it('keeps a box inside a containing box (ref constraints)', () => {
    expect(calcViewportAxisConstraints({ min: 10, max: 60 }, { min: 0, max: 300 })).toEqual({ min: -10, max: 240 });
    // A container smaller than the box swaps the limits.
    expect(calcViewportAxisConstraints({ min: 0, max: 300 }, { min: 50, max: 100 })).toEqual({ min: -200, max: 50 });
    expect(calcOrigin({ min: 50, max: 50 }, { min: 0, max: 100 })).toBe(0.5);
  });
});

describe('dragging', () => {
  it('moves x/y with the pointer, limited by object constraints, and calls the drag callbacks', async () => {
    const onDragStart = vi.fn();
    const onDragEnd = vi.fn();
    const el = document.createElement('div');
    document.body.appendChild(el);
    rect(el, { left: 0, top: 0, width: 50, height: 50 });
    __kmRef(() => ({ drag: true, dragConstraints: { left: 0, right: 100, top: 0, bottom: 40 }, dragElastic: 0, dragMomentum: false, onDragStart, onDragEnd }), undefined, undefined, 'div', [dragFeatures])(el);
    flushMotionMounts();
    await advance(17);
    el.dispatchEvent(pointer('pointerdown', 10, 10));
    for (let i = 1; i <= 10; i++) {
      window.dispatchEvent(pointer('pointermove', 10 + i * 20, 10 + i * 10));
      await advance(17);
    }
    expect(el.style.transform).toBe('translateX(100px) translateY(40px)');
    window.dispatchEvent(pointer('pointerup', 210, 110));
    await advance(100);
    expect(onDragStart).toHaveBeenCalled();
    expect(onDragEnd).toHaveBeenCalled();
    expect(el.style.touchAction).toBe('none');
  });

  it('applies the moves no frame ran for when the pointer is released', async () => {
    const onDragEnd = vi.fn();
    const el = document.createElement('div');
    document.body.appendChild(el);
    rect(el, { left: 0, top: 0, width: 50, height: 50 });
    __kmRef(() => ({ drag: true, dragElastic: 0, dragMomentum: false, onDragEnd }), undefined, undefined, 'div', [dragFeatures])(el);
    flushMotionMounts();
    await advance(17);
    // The whole gesture lands between two frames.
    el.dispatchEvent(pointer('pointerdown', 10, 10));
    for (let i = 1; i <= 12; i++) window.dispatchEvent(pointer('pointermove', 10 + i * 10, 10 + i * 5));
    window.dispatchEvent(pointer('pointerup', 130, 70));
    await advance(100);
    expect(el.style.transform).toBe('translateX(120px) translateY(60px)');
    expect(onDragEnd).toHaveBeenCalled();
  });

  it('locks to one axis with drag="x" and starts from drag controls', async () => {
    const controls = createDragControls();
    const el = document.createElement('div');
    document.body.appendChild(el);
    rect(el, { left: 0, top: 0, width: 50, height: 50 });
    __kmRef(() => ({ drag: 'x', dragControls: controls, dragListener: false, dragMomentum: false }), undefined, undefined, 'div', [dragFeatures])(el);
    flushMotionMounts();
    await advance(17);
    const handle = document.createElement('button');
    document.body.appendChild(handle);
    handle.addEventListener('pointerdown', (e) => controls.start(e as PointerEvent));
    handle.dispatchEvent(pointer('pointerdown', 0, 0));
    for (let i = 1; i <= 5; i++) {
      window.dispatchEvent(pointer('pointermove', i * 10, i * 10));
      await advance(17);
    }
    window.dispatchEvent(pointer('pointerup', 50, 50));
    await advance(17);
    expect(el.style.transform).toBe('translateX(50px)');
    expect(el.style.touchAction).toBe('');
  });
});
