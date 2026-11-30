import { afterEach, describe, expect, it } from 'vitest';
import { createElement as h, render } from 'preact';
import { act } from 'preact/test-utils';
import { useContext, useRef } from 'preact/hooks';
import Lenis, { LenisContext, ReactLenis, SmoothScroll, createScrollState, useLenis, type LenisRef } from './index.js';
import { pageScroller, rootLenisStore } from '@krate/scroll/engine';

let host: HTMLElement;

afterEach(() => {
  if (host) act(() => render(null, host));
  document.body.innerHTML = '';
  document.documentElement.className = '';
});

function mount(vnode: unknown): HTMLElement {
  host = document.createElement('div');
  document.body.appendChild(host);
  act(() => render(vnode as Parameters<typeof render>[0], host));
  return host;
}

describe('@krate/scroll/island', () => {
  it('renders the wrapper and content divs and starts an instance on them, with a ref', () => {
    const refs: Array<LenisRef | null> = [];
    function App() {
      const ref = useRef<LenisRef | null>(null);
      refs.push(ref.current);
      return h(ReactLenis, { ref, className: 'scroller', id: 'w', options: { autoRaf: false, lerp: 0.3 } }, h('p', null, 'hi'));
    }
    const el = mount(h(App, null));
    const wrapper = el.querySelector('#w') as HTMLDivElement;
    expect(wrapper.firstElementChild!.innerHTML).toBe('<p>hi</p>');
    const lenis = Lenis.get(wrapper)!;
    expect(lenis).toBeInstanceOf(Lenis);
    expect(lenis.options.lerp).toBe(0.3);
    expect(wrapper.classList.contains('scroller')).toBe(true);
    expect(wrapper.classList.contains('lenis')).toBe(true);
    expect(pageScroller()).toBeUndefined();
    expect(SmoothScroll).toBe(ReactLenis);
  });

  it('useLenis gets the nearest instance, runs callbacks by priority and the root store backs it', () => {
    const calls: string[] = [];
    let local: Lenis | undefined;
    let rootSeen: Lenis | undefined;
    function Inner() {
      local = useLenis(() => calls.push('low'), [], 1);
      useLenis(() => calls.push('high'), [], -1);
      return null;
    }
    function Outside() {
      rootSeen = useLenis();
      return null;
    }
    mount(
      h('div', null, [
        h(ReactLenis, { root: true, options: { autoRaf: false } }, h(Inner, null)),
        h(Outside, null),
      ]),
    );
    expect(local).toBeInstanceOf(Lenis);
    expect(local!.options.wrapper).toBe(window);
    expect(rootSeen).toBe(local);
    expect(rootLenisStore().get()!.lenis).toBe(local);
    expect(pageScroller()).toBeDefined();
    calls.length = 0;
    act(() => local!.resize());
    expect(calls).toEqual(['high', 'low']);
    act(() => render(null, host));
    expect(rootLenisStore().get()).toBeNull();
    expect(pageScroller()).toBeUndefined();
  });

  it('exposes LenisContext and createScrollState', () => {
    let ctx: unknown;
    let stopped: boolean | undefined;
    function Probe() {
      ctx = useContext(LenisContext);
      const s = createScrollState();
      stopped = s.isStopped();
      const l = useLenis();
      return h('button', { onClick: () => l?.stop() }, 'x');
    }
    const el = mount(h(ReactLenis, { options: { autoRaf: false } }, h(Probe, null)));
    expect((ctx as { lenis?: Lenis }).lenis).toBeInstanceOf(Lenis);
    act(() => (el.querySelector('button') as HTMLButtonElement).click());
    expect(stopped).toBe(true);
  });
});
