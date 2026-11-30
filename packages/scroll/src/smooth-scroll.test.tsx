import { afterEach, describe, expect, it } from 'vitest';
import { createRoot } from '@krate/runtime';
import Lenis, { SmoothScroll, ReactLenis, createLenis, createScrollState, useLenis, type LenisRef } from './index.js';
import { pageScroller, rootLenisStore } from '@krate/scroll/engine';

const tick = () => new Promise<void>((r) => setTimeout(r, 0));

let disposers: Array<() => void> = [];

function render(fn: () => unknown): HTMLElement {
  const host = document.createElement('div');
  document.body.appendChild(host);
  createRoot((dispose) => {
    disposers.push(dispose);
    host.appendChild(fn() as Node);
  });
  return host;
}

afterEach(() => {
  for (const d of disposers) d();
  disposers = [];
  document.body.innerHTML = '';
  document.documentElement.className = '';
});

describe('<SmoothScroll>', () => {
  it('renders the wrapper and content divs, then starts an instance on them', async () => {
    let ref: LenisRef | undefined;
    const host = render(() => (
      <SmoothScroll class="scroller" id="s" data-test="x" ref={(r: LenisRef) => (ref = r)} options={{ lerp: 0.2 }}>
        <p>hello</p>
      </SmoothScroll>
    ));
    const wrapper = host.querySelector('#s') as HTMLDivElement;
    expect(wrapper.getAttribute('data-test')).toBe('x');
    expect(wrapper.firstElementChild!.innerHTML).toBe('<p>hello</p>');
    expect(wrapper.classList.contains('lenis')).toBe(false);
    await tick();
    expect(ref!.lenis).toBeInstanceOf(Lenis);
    expect(ref!.wrapper).toBe(wrapper);
    expect(ref!.content).toBe(wrapper.firstElementChild);
    expect(ref!.lenis!.options.wrapper).toBe(wrapper);
    expect(ref!.lenis!.options.lerp).toBe(0.2);
    expect(ref!.lenis!.options.autoRaf).toBe(true);
    expect(wrapper.className).toBe('scroller lenis');
    // A nested instance is not the page scroller.
    expect(pageScroller()).toBeUndefined();
    disposers.pop()!();
    expect(wrapper.className).toBe('scroller');
    expect(ref!.lenis).toBeUndefined();
  });

  it('with root, renders only its children and scrolls the window as the root instance', async () => {
    let seen: Lenis | undefined;
    function Child() {
      const lenis = useLenis((l) => (seen = l));
      return <button onClick={() => lenis.scrollTo(0)}>{String(typeof lenis.scrollTo)}</button>;
    }
    const host = render(() => (
      <ReactLenis root options={{ autoRaf: false }}>
        <Child />
      </ReactLenis>
    ));
    expect(host.querySelector('button')!.outerHTML).toBe('<button>function</button>');
    await tick();
    expect(seen).toBeInstanceOf(Lenis);
    expect(seen!.options.wrapper).toBe(window);
    expect(seen!.options.autoRaf).toBe(false);
    expect(rootLenisStore().get()!.lenis).toBe(seen);
    expect(pageScroller()).toBeDefined();
    disposers.pop()!();
    expect(rootLenisStore().get()).toBeNull();
    expect(pageScroller()).toBeUndefined();
  });

  // The automatic JSX transform of these tests renders children before their
  // parent, so a child finds the root instance through its store; the
  // compiled context path is covered by TestBrowserScroll.
  it('useLenis runs callbacks on every scroll event in priority order; the handle forwards to the instance', async () => {
    const order: string[] = [];
    let handle: Lenis | undefined;
    function A() {
      useLenis(() => order.push('a'), [], 1);
      return null;
    }
    function B() {
      handle = useLenis(() => order.push('b'), [], -1);
      return null;
    }
    render(() => (
      <SmoothScroll root options={{ autoRaf: false }}>
        <A />
        <B />
      </SmoothScroll>
    ));
    // Before mount the handle's methods do nothing and its values are undefined.
    expect(handle!.scroll).toBeUndefined();
    expect(() => handle!.scrollTo(10)).not.toThrow();
    expect(typeof handle!.on('scroll', () => {})).toBe('function');
    await tick();
    order.length = 0;
    handle!.resize();
    expect(order).toEqual(['b', 'a']);
    expect(handle!.limit).toBe(handle!.dimensions.limit.y);
    expect(handle!.isStopped).toBe(false);
    handle!.stop();
    expect(handle!.isStopped).toBe(true);
  });

  it('createLenis and createScrollState give signals; outside any component they follow the root instance', async () => {
    let get: (() => Lenis | undefined) | undefined;
    let state: ReturnType<typeof createScrollState> | undefined;
    function Reader() {
      get = createLenis();
      state = createScrollState();
      return <span />;
    }
    render(() => <Reader />);
    expect(get!()).toBeUndefined();
    render(() => <SmoothScroll root options={{ autoRaf: false }}>{null}</SmoothScroll>);
    await tick();
    const lenis = get!();
    expect(lenis).toBeInstanceOf(Lenis);
    lenis!.stop();
    expect(state!.isStopped()).toBe(true);
    expect(state!.progress()).toBe(lenis!.progress);
  });
});
