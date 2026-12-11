import { createElement as h, render, type VNode } from 'preact';
import { useState } from 'preact/hooks';
import { act } from 'preact/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushFrame, frameData, MotionGlobalConfig } from '../engine/index.js';
import { AnimatePresence, LazyMotion, m, motion, MotionConfig, domAnimation, useMotionValue, useTransform, Reorder } from './index.js';

const E = h as unknown as (type: unknown, props?: Record<string, unknown> | null, ...children: unknown[]) => VNode;
const containers: HTMLElement[] = [];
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
  for (const c of containers.splice(0)) act(() => render(null, c));
  MotionGlobalConfig.useManualTiming = false;
});

function mount(vnode: VNode): HTMLElement {
  const el = document.createElement('div');
  document.body.appendChild(el);
  containers.push(el);
  act(() => render(vnode, el));
  return el;
}

describe('@krate/motion in a Preact island', () => {
  it('renders the initial state first (as the server does), then animates', async () => {
    const el = mount(E(motion.div, { id: 'a', initial: { opacity: 0, x: 20 }, animate: { opacity: 1, x: 0 }, transition: { duration: 0.1, ease: 'linear' }, 'data-x': '1', whileHover: { scale: 2 } }, 'hi'));
    const div = el.querySelector('#a') as HTMLElement;
    expect(div.style.opacity).toBe('0');
    expect(div.style.transform).toBe('translateX(20px)');
    expect(div.getAttribute('data-x')).toBe('1');
    expect(div.hasAttribute('whilehover')).toBe(false);
    await advance(150);
    expect(div.style.opacity).toBe('1');
    expect(div.style.transform).toBe('none');
  });

  it('re-animates when state changes the animate prop', async () => {
    let set!: (n: number) => void;
    function Box() {
      const [x, setX] = useState(0);
      set = setX;
      return E(motion.div, { id: 'b', animate: { x }, transition: { duration: 0.1 } });
    }
    const el = mount(E(Box));
    await advance(17);
    act(() => set(50));
    await advance(200);
    expect((el.querySelector('#b') as HTMLElement).style.transform).toBe('translateX(50px)');
  });

  it('passes variants to children and staggers them', async () => {
    const list = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { staggerChildren: 0.1, duration: 0.05 } } };
    const item = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { duration: 0.05 } } };
    const el = mount(E(motion.ul, { variants: list, initial: 'hidden', animate: 'show' }, [0, 1, 2].map((i) => E(motion.li, { key: i, variants: item }, String(i)))));
    const lis = Array.from(el.querySelectorAll('li')) as HTMLElement[];
    expect(lis.map((li) => li.style.opacity)).toEqual(['0', '0', '0']);
    await advance(80);
    expect(lis[0].style.opacity).toBe('1');
    expect(lis[2].style.opacity).toBe('0');
    await advance(300);
    expect(lis.map((li) => li.style.opacity)).toEqual(['1', '1', '1']);
  });

  it('AnimatePresence keeps a removed child until its exit finishes', async () => {
    let set!: (v: boolean) => void;
    const onExitComplete = vi.fn();
    function App() {
      const [show, setShow] = useState(true);
      set = setShow;
      return E(AnimatePresence, { onExitComplete }, show ? E(motion.p, { key: 'p', id: 'p', initial: { opacity: 1 }, animate: { opacity: 1 }, exit: { opacity: 0 }, transition: { duration: 0.1 } }, 'x') : null);
    }
    const el = mount(E(App));
    await advance(17);
    act(() => set(false));
    await advance(17);
    expect(el.querySelector('#p')).not.toBeNull();
    await advance(200);
    act(() => {});
    expect(el.querySelector('#p')).toBeNull();
    expect(onExitComplete).toHaveBeenCalledTimes(1);
  });

  it('AnimatePresence initial={false} renders the animate state first', () => {
    const el = mount(E(AnimatePresence, { initial: false }, E(motion.div, { key: 'a', id: 'c', initial: { opacity: 0 }, animate: { opacity: 1 } })));
    expect((el.querySelector('#c') as HTMLElement).style.opacity).toBe('1');
  });

  it('motion values in style and useTransform render without re-rendering', async () => {
    let x!: any;
    let renders = 0;
    function Box() {
      renders++;
      x = useMotionValue(0);
      const opacity = useTransform(x, [0, 100], [1, 0]);
      return E(motion.div, { id: 'd', style: { x, opacity } });
    }
    const el = mount(E(Box));
    x.set(50);
    await advance(34);
    const div = el.querySelector('#d') as HTMLElement;
    expect(div.style.transform).toBe('translateX(50px)');
    expect(div.style.opacity).toBe('0.5');
    expect(renders).toBe(1);
  });

  it('MotionConfig gives the default transition and LazyMotion strict rejects motion', () => {
    const el = mount(E(MotionConfig, { transition: { duration: 0 } }, E(LazyMotion, { features: domAnimation }, E(m.span, { id: 'e', animate: { opacity: 0.5 } }))));
    expect(el.querySelector('#e')).not.toBeNull();
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(() => mount(E(LazyMotion, { features: domAnimation, strict: true }, E(motion.span, {})))).toThrow(/LazyMotion/);
    spy.mockRestore();
  });

  it('Reorder renders a list of draggable items', () => {
    const el = mount(E(Reorder.Group, { axis: 'y', values: [1, 2], onReorder: () => {} }, [1, 2].map((v) => E(Reorder.Item, { key: v, value: v }, String(v)))));
    expect(el.querySelectorAll('ul > li')).toHaveLength(2);
    expect((el.querySelector('li') as HTMLElement).style.touchAction).toBe('pan-x');
  });
});
