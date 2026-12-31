// @vitest-environment node
import { expect, test, vi } from 'vitest';
import { jsx, renderToStringAsync, Suspense } from './server.js';

const wait = (ms = 0) => new Promise<void>((ok) => setTimeout(ok, ms));

test('renders async components at any depth beside those that are not', async () => {
  const Slow = async ({ n, children }: any) => (await wait(n), jsx('b', { children: [n, children] }));
  const Plain = ({ children }: any) => jsx('i', { children });
  const html = await renderToStringAsync(
    jsx('div', { children: [jsx(Plain, { children: jsx(Slow, { n: 5, children: jsx(Slow, { n: 1 }) }) }), 'x', jsx(Slow, { n: 0 }), Promise.resolve('<')] }),
  );
  expect(html).toBe('<div><i><b>5<b>1</b></b></i>x<b>0</b>&lt;</div>');
});

test('runs components that are not async in document order', async () => {
  const seen: string[] = [];
  const C = ({ id, children }: any) => (seen.push(id), children);
  await renderToStringAsync(jsx('p', { children: [jsx(C, { id: 'a', children: jsx(C, { id: 'b' }) }), jsx(C, { id: 'c' })] }));
  expect(seen).toEqual(['a', 'b', 'c']);
});

test('fails with the first error and leaves no rejection of a sibling unhandled', async () => {
  const unhandled = vi.fn();
  process.on('unhandledRejection', unhandled);
  try {
    const Late = async () => {
      await wait(1);
      throw new Error('late');
    };
    const Now = () => {
      throw new Error('now');
    };
    await expect(renderToStringAsync(jsx('p', { children: [jsx(Late, {}), jsx(Now, {}), jsx(Late, {})] }))).rejects.toThrow('now');
    await wait(10);
    expect(unhandled).not.toHaveBeenCalled();
  } finally {
    process.off('unhandledRejection', unhandled);
  }
});

test('renders a component again once what it threw has settled, also when that failed', async () => {
  let done = 0;
  const Uses = () => {
    if (done < 2) throw done++ ? Promise.reject(new Error('no')) : Promise.resolve();
    return 'ready';
  };
  expect(await renderToStringAsync(jsx(Suspense, { fallback: 'wait', children: jsx(Uses, {}) }))).toContain('ready');
});

test('leaves out what is no attribute, each time', async () => {
  const props = { onClick: 'x', __own: 'x', key: 'x', ref: 'x', 'a b': 'x', className: 'c', title: 'a & b' };
  for (let i = 0; i < 2; i++) expect(await renderToStringAsync(jsx('p', props))).toBe('<p class="c" title="a &amp; b"></p>');
});
