import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushFrame, frameData } from './frameloop.js';
import { __kmRef, __kmScope, flushMotionMounts } from './krate.js';
import { gestureFeatures } from './gesture-features.js';
import { animationControls } from './animate.js';
import { motionValue } from './motion-value.js';
import { makeLatestValues, MotionNode, nodeStore } from './node.js';
import { MotionGlobalConfig } from './utils.js';

const rt = globalThis as any;
let now = 0;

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

const settle = async (): Promise<void> => {
  for (let i = 0; i < 30; i++) await Promise.resolve();
};

/** Runs frames for `ms`, letting promise callbacks run between frames as in a browser. */
async function advance(ms: number): Promise<void> {
  const end = now + ms;
  while (now < end) {
    now = Math.min(end, now + 1000 / 60);
    flushFrame(now);
    await settle();
  }
}

/** Builds an element and attaches a compiled motion ref to it, as the compiler does. */
function motionEl(tag: string, getProps: () => Record<string, any>, parent: Element = document.body, scope?: unknown, features = [gestureFeatures]): HTMLElement {
  const el = document.createElement(tag);
  parent.appendChild(el);
  const cleanup = __kmRef(getProps, undefined, scope, tag, features)(el);
  (el as any).__cleanup = cleanup;
  return el;
}

describe('initial state', () => {
  it('matches what the server renders: initial, or animate under initial={false}', async () => {
    expect(makeLatestValues({ initial: { opacity: 0, x: [10, 20] }, animate: { opacity: 1 } }, undefined, null, {})).toEqual({ opacity: 0, x: 10 });
    expect(makeLatestValues({ initial: false, animate: { opacity: 1, x: [10, 20] } }, undefined, null, {})).toEqual({ opacity: 1, x: 20 });
    expect(makeLatestValues({ initial: { opacity: 0 }, animate: { opacity: 1 } }, undefined, { isPresent: true, initial: false }, {})).toEqual({ opacity: 1 });
    const variants = { hidden: { opacity: 0, transitionEnd: { display: 'none' } }, show: (i: number) => ({ opacity: 1, x: i * 10 }) };
    expect(makeLatestValues({ variants }, { initial: 'hidden' }, null, {})).toEqual({ opacity: 0, display: 'none' });
    expect(makeLatestValues({ variants, custom: 2, initial: false }, { animate: 'show' }, null, {})).toEqual({ opacity: 1, x: 20 });
  });
});

describe('compiled elements', () => {
  it('animate from initial to animate on mount, and again when a signal changes', async () => {
    const [open, setOpen] = rt.createSignal(false);
    const onStart = vi.fn();
    const onComplete = vi.fn();
    const el = motionEl('div', () => ({
      initial: { opacity: 0 },
      animate: { opacity: 1, x: open() ? 100 : 0 },
      transition: { duration: 0.1, ease: 'linear' },
      onAnimationStart: onStart,
      onAnimationComplete: onComplete,
    }));
    flushMotionMounts();
    expect(el.style.opacity).toBe('0');
    await advance(50);
    expect(Number(el.style.opacity)).toBeGreaterThan(0.3);
    await advance(100);
    expect(el.style.opacity).toBe('1');
    await settle();
    expect(onStart).toHaveBeenCalled();
    expect(onComplete).toHaveBeenCalled();
    setOpen(true);
    rt.krateFlushSync();
    await advance(50);
    expect(el.style.transform).toMatch(/translateX\((4|5|6)\d(\.\d+)?px\)/);
    await advance(100);
    expect(el.style.transform).toBe('translateX(100px)');
  });

  it('propagates variants to children and staggers them in document order', async () => {
    const list = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { staggerChildren: 0.1, duration: 0.1, ease: 'linear' } } };
    const item = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { duration: 0.1, ease: 'linear' } } };
    const ul = motionEl('ul', () => ({ variants: list, initial: 'hidden', animate: 'show' }));
    const items = [0, 1, 2].map(() => motionEl('li', () => ({ variants: item }), ul));
    flushMotionMounts();
    expect(items.map((li) => li.style.opacity)).toEqual(['0', '0', '0']);
    await advance(120);
    const op = items.map((li) => Number(li.style.opacity));
    expect(op[0]).toBe(1);
    expect(op[1]).toBeGreaterThan(0);
    expect(op[1]).toBeLessThan(1);
    expect(op[2]).toBe(0);
    await advance(300);
    expect(items.map((li) => li.style.opacity)).toEqual(['1', '1', '1']);
  });

  it('orders children last-first with staggerDirection -1 and waits with when: beforeChildren', async () => {
    const list = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { when: 'beforeChildren', duration: 0.1, ease: 'linear', staggerChildren: 0.05, staggerDirection: -1 } } };
    const item = { hidden: { x: 0 }, show: { x: 10, transition: { duration: 0.05, ease: 'linear' } } };
    const ul = motionEl('ul', () => ({ variants: list, initial: 'hidden', animate: 'show' }));
    const a = motionEl('li', () => ({ variants: item }), ul);
    const b = motionEl('li', () => ({ variants: item }), ul);
    flushMotionMounts();
    await advance(90);
    expect(a.style.transform).toBe('none');
    await advance(80);
    expect(b.style.transform).toBe('translateX(10px)');
    expect(a.style.transform).not.toBe('translateX(10px)');
    await advance(200);
    expect(a.style.transform).toBe('translateX(10px)');
  });

  it('whileHover and whileTap with synthetic pointer events, and the gesture callbacks', async () => {
    const onHoverStart = vi.fn();
    const onTap = vi.fn();
    const el = motionEl('button', () => ({ whileHover: { scale: 1.2 }, whileTap: { scale: 0.8 }, transition: { duration: 0.05 }, onHoverStart, onTap }));
    flushMotionMounts();
    el.dispatchEvent(new PointerEvent('pointerenter', { pointerType: 'mouse' }));
    await advance(100);
    expect(el.style.transform).toBe('scale(1.2)');
    el.dispatchEvent(new PointerEvent('pointerdown', { pointerType: 'mouse', isPrimary: true, button: 0, bubbles: true }));
    await advance(100);
    expect(el.style.transform).toBe('scale(0.8)');
    el.dispatchEvent(new PointerEvent('pointerup', { pointerType: 'mouse', isPrimary: true, button: 0, bubbles: true }));
    await advance(100);
    expect(el.style.transform).toBe('scale(1.2)');
    el.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }));
    await advance(100);
    expect(el.style.transform).toBe('none');
    expect(onHoverStart).toHaveBeenCalledTimes(1);
    expect(onTap).toHaveBeenCalledTimes(1);
    // A touch "hover" is ignored.
    el.dispatchEvent(new PointerEvent('pointerenter', { pointerType: 'touch' }));
    await advance(100);
    expect(el.style.transform).toBe('none');
  });

  it('style motion values render without animating, and transitionEnd lands after the animation', async () => {
    const x = motionValue(5);
    const el = motionEl('div', () => ({ style: { x }, animate: { opacity: 0, transitionEnd: { display: 'none' } }, transition: { duration: 0.05 } }));
    flushMotionMounts();
    expect(el.style.transform).toBe('translateX(5px)');
    x.set(20);
    await advance(17);
    expect(el.style.transform).toBe('translateX(20px)');
    await advance(100);
    await settle();
    await advance(17);
    expect(el.style.display).toBe('none');
  });

  it('animation controls drive the elements they are passed to', async () => {
    const controls = animationControls();
    const el = motionEl('div', () => ({ animate: controls, variants: { big: { scale: 2 } }, transition: { duration: 0.05 } }));
    flushMotionMounts();
    controls.mount();
    const done = controls.start('big');
    await advance(100);
    await done;
    expect(el.style.transform).toBe('scale(2)');
    controls.set({ scale: 3 });
    await advance(17);
    expect(el.style.transform).toBe('scale(3)');
  });

  it('jumps to the target under reduced motion for transforms (MotionConfig reducedMotion="always")', async () => {
    const config = __kmScope('config', () => ({ reducedMotion: 'always' }));
    const el = motionEl('div', () => ({ initial: { x: 0, opacity: 0 }, animate: { x: 100, opacity: 1 }, transition: { duration: 1 } }), document.body, config);
    flushMotionMounts();
    await advance(34);
    expect(el.style.transform).toBe('translateX(100px)');
    expect(Number(el.style.opacity)).toBeLessThan(1);
  });
});

describe('AnimatePresence', () => {
  it('keeps a removed element until its exit animation ends, then calls onExitComplete', async () => {
    const onExitComplete = vi.fn();
    const presence = __kmScope('presence', () => ({ onExitComplete }));
    const [show, setShow] = rt.createSignal(true);
    const root = document.createElement('div');
    document.body.appendChild(root);
    const start = document.createComment('k');
    const end = document.createComment('/k');
    root.append(start, end);
    let el: HTMLElement | null = null;
    rt.createEffect(() => {
      if (show()) {
        el = document.createElement('section');
        root.insertBefore(el, end);
        __kmRef(() => ({ initial: { opacity: 0 }, animate: { opacity: 1 }, exit: { opacity: 0 }, transition: { duration: 0.1, ease: 'linear' } }), undefined, presence, 'section')(el);
      } else {
        rt.clearNodes(start, end);
      }
    });
    flushMotionMounts();
    await advance(150);
    expect(el!.style.opacity).toBe('1');
    setShow(false);
    rt.krateFlushSync();
    expect(el!.isConnected).toBe(true);
    await advance(50);
    expect(Number(el!.style.opacity)).toBeLessThan(1);
    await advance(100);
    await settle();
    expect(el!.isConnected).toBe(false);
    await advance(17);
    expect(onExitComplete).toHaveBeenCalledTimes(1);
  });

  it('exits removed rows of a keyed list and keeps the others', async () => {
    const presence = __kmScope('presence', () => ({}));
    const [items, setItems] = rt.createSignal(['a', 'b']);
    const ul = document.createElement('ul');
    document.body.appendChild(ul);
    ul.appendChild(
      rt
        .krateList(
          items,
          (i: string) => i,
          (i: string) => {
            const li = rt.h('li', { id: 'row-' + i, ref: __kmRef(() => ({ exit: { opacity: 0 }, transition: { duration: 0.1 } }), undefined, presence, 'li') }, i);
            return li;
          },
          0,
        )
        .mount(),
    );
    flushMotionMounts();
    setItems(['b']);
    rt.krateFlushSync();
    const a = document.getElementById('row-a')!;
    expect(a).not.toBeNull();
    await advance(150);
    await settle();
    expect(document.getElementById('row-a')).toBeNull();
    expect(document.getElementById('row-b')).not.toBeNull();
  });

  it('mode="wait" mounts an entering element after the exit, and initial={false} skips the first enter', async () => {
    const presence = __kmScope('presence', () => ({ mode: 'wait', initial: false }));
    const root = document.createElement('div');
    document.body.appendChild(root);
    const start = document.createComment('k');
    const end = document.createComment('/k');
    root.append(start, end);
    const first = document.createElement('p');
    root.insertBefore(first, end);
    __kmRef(() => ({ initial: { opacity: 0 }, animate: { opacity: 1 }, exit: { opacity: 0 }, transition: { duration: 0.1 } }), undefined, presence, 'p')(first);
    flushMotionMounts();
    expect(first.style.opacity).toBe('1');
    rt.clearNodes(start, end);
    const second = document.createElement('p');
    root.insertBefore(second, end);
    __kmRef(() => ({ initial: { opacity: 0 }, animate: { opacity: 1 }, exit: { opacity: 0 }, transition: { duration: 0.1 } }), undefined, presence, 'p')(second);
    await settle();
    flushMotionMounts();
    expect(second.style.display).toBe('none');
    await advance(50);
    expect(second.style.display).toBe('none');
    await advance(80);
    expect(first.isConnected).toBe(false);
    expect(second.style.display).toBe('');
    expect(Number(second.style.opacity)).toBeLessThan(1);
    await advance(150);
    expect(second.style.opacity).toBe('1');
  });
});

describe('MotionNode', () => {
  it('reads unset values from the element and stores nodes by element', async () => {
    const el = document.createElement('div');
    el.style.opacity = '0.25';
    document.body.appendChild(el);
    const node = new MotionNode({ props: {}, tag: 'div' });
    node.mount(el);
    expect(nodeStore.get(el)).toBe(node);
    expect(node.readValue('opacity')).toBe(0.25);
    node.unmount();
    expect(nodeStore.get(el)).toBeUndefined();
  });
});
