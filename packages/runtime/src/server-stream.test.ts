import { describe, it, expect } from 'vitest';
import { createResource } from './resource';
import { jsx, renderToStreamAsync, renderToStringAsync, Suspense } from './server';
import { use, useState, useReducer, useRef, useMemo, useDeferredValue, useSyncExternalStore } from './react-server';

function later<T>(value: T, ms: number): Promise<T> {
  return new Promise((ok) => setTimeout(() => ok(value), ms));
}

function Text(props: { source: Promise<string> }) {
  return jsx('span', { children: use(props.source) });
}

describe('server hooks', () => {
  it('return their initial state as React renders on the server', async () => {
    function C() {
      const [a] = useState(() => 'lazy');
      const [b] = useReducer((s: number) => s + 1, 1, (n: number) => n * 10);
      const r = useRef(5);
      const m = useMemo(() => 'memo', []);
      const d = useDeferredValue('value', 'initial');
      const e = useDeferredValue('only');
      const s = useSyncExternalStore(() => () => {}, () => 'client', () => 'server');
      return jsx('p', { children: [a, b, r.current, m, d, e, s].join(' ') });
    }
    expect(await renderToStringAsync(jsx(C, {}))).toBe('<p>lazy 10 5 memo initial only server</p>');
    function NoServerSnapshot() {
      return jsx('p', { children: useSyncExternalStore(() => () => {}, () => 'client') });
    }
    await expect(renderToStringAsync(jsx(NoServerSnapshot, {}))).rejects.toThrow(/getServerSnapshot/);
  });

  it('use() suspends and the component renders again with the value', async () => {
    const html = await renderToStringAsync(jsx(Text, { source: later('done', 5) }));
    expect(html).toBe('<span>done</span>');
  });
});

describe('renderToStreamAsync', () => {
  it('shows the fallback of a boundary that reads a loading resource', async () => {
    const load = () => new Promise<string>(() => {});
    function Slow(props: { options?: object }) {
      const [r] = createResource(1, load, props.options as {});
      return jsx('b', { children: r() });
    }
    function Careful() {
      const [r] = createResource(1, load);
      return jsx('b', { children: r.loading ? 'busy' : r() });
    }
    const render = (child: unknown) =>
      renderToStreamAsync(jsx(Suspense, { fallback: jsx('i', { children: 'wait' }), children: child }), {
        defer: () => {},
      });
    const fallback = '<!--k:ks0:fallback--><i>wait</i><!--/k:ks0:fallback-->';
    expect(await render(jsx(Slow, {}))).toBe(fallback);
    expect(await render(jsx(Slow, { options: {} }))).toBe(fallback);
    expect(await render(jsx(Slow, { options: { initialData: 'now' } }))).toBe('<!--k:ks0--><b>now</b><!--/k:ks0-->');
    expect(await render(jsx(Careful, {}))).toBe('<!--k:ks0--><b>busy</b><!--/k:ks0-->');
    expect((globalThis as { __krateSuspenseHook?: unknown }).__krateSuspenseHook).toBe(undefined);
  });

  it('defers slow boundaries with their fallback and inlines ready ones', async () => {
    const deferred: Array<{ id: string; html: Promise<string> }> = [];
    const page = jsx('main', {
      children: [
        jsx(Suspense, { fallback: jsx('i', { children: 'wait' }), children: jsx(Text, { source: later('slow', 20) }) }),
        jsx(Suspense, { fallback: jsx('i', { children: 'never' }), children: jsx('b', { children: 'now' }) }),
      ],
    });
    const html = await renderToStreamAsync(page, { defer: (id, h) => deferred.push({ id, html: h }) });
    expect(html).toBe('<main><!--krate:h:ks0--><i>wait</i><!--/krate:h:ks0--><!--k:ks1--><b>now</b><!--/k:ks1--></main>');
    expect(deferred.map((d) => d.id)).toEqual(['ks0']);
    expect(await deferred[0].html).toBe('<span>slow</span>');
  });

  it('keeps concurrent renders apart', async () => {
    const render = (v: string) => {
      const ids: string[] = [];
      const done = renderToStreamAsync(
        jsx(Suspense, { fallback: 'f', children: jsx(Text, { source: later(v, 10) }) }),
        { defer: (id) => ids.push(id) },
      );
      return done.then((html) => ({ html, ids }));
    };
    const [a, b] = await Promise.all([render('a'), render('b')]);
    expect(a.ids).toEqual(['ks0']);
    expect(b.ids).toEqual(['ks0']);
    expect(a.html).toBe(b.html);
  });

  it('renders like renderToStringAsync without a stream', async () => {
    const tree = jsx(Suspense, { fallback: 'f', children: jsx(Text, { source: later('x', 5) }) });
    expect(await renderToStringAsync(tree)).toBe('<span>x</span>');
  });
});
