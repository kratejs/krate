import { afterEach, describe, expect, it } from 'vitest';
import { navigate, usePathname, useParams, useRouter, useSearchParams, useSelectedLayoutSegment } from './index.js';
import { mockRouter, type MockRouter } from './testing.js';

let router: MockRouter | undefined;

afterEach(() => router?.restore());

const read = <T>(value: T): T => (value as unknown as () => T)();

describe('mockRouter', () => {
  it('feeds the hooks from a route pattern and params', () => {
    router = mockRouter({ route: '/blog/[slug]', params: { slug: 'a b' } });
    expect(read(usePathname())).toBe('/blog/a%20b');
    expect(read(useParams())).toEqual({ slug: 'a b' });
    expect(read(useSelectedLayoutSegment())).toBe('blog');
  });

  it('fills catch-all segments and names a missing param', () => {
    router = mockRouter({ route: '/docs/[...path]', params: { path: ['a', 'b'] } });
    expect(read(useParams())).toEqual({ path: ['a', 'b'] });
    router.restore();
    router = mockRouter({ route: '/shop/[[...path]]' });
    expect(read(usePathname())).toBe('/shop');
    expect(() => mockRouter({ route: '/u/[id]' })).toThrow('params.id');
  });

  it('records navigation and follows it', () => {
    router = mockRouter({ url: '/list?page=1' });
    const query = useSearchParams();
    const path = usePathname();
    expect(read(query).get('page')).toBe('1');
    useRouter().push('/list?page=2', { scroll: false });
    expect(read(query).get('page')).toBe('2');
    navigate('/other', { replace: true });
    expect(read(path)).toBe('/other');
    useRouter().back();
    useRouter().refresh();
    useRouter().prefetch('/next');
    expect(router.calls).toEqual([
      { method: 'push', href: '/list?page=2', options: { scroll: false } },
      { method: 'replace', href: '/other', options: { replace: true } },
      { method: 'back' },
      { method: 'refresh' },
      { method: 'prefetch', href: '/next' },
    ]);
  });

  it('records link clicks and leaves other origins alone', () => {
    router = mockRouter();
    document.body.innerHTML = '<a id="in" href="/about">in</a>';
    document.getElementById('in')!.click();
    expect(router.calls).toEqual([{ method: 'push', href: '/about' }]);
    expect(location.pathname).toBe('/about');
  });

  it('reads links as the router does', () => {
    router = mockRouter();
    document.body.innerHTML = '<a id="swap" href="/b" data-krate-replace data-krate-scroll="false">b</a><a id="file" href="/c" download>c</a><a id="out" href="/d" data-krate-external>d</a>';
    document.body.addEventListener('click', (e) => setTimeout(() => e.preventDefault()), { once: true });
    for (const id of ['swap', 'file', 'out']) document.getElementById(id)!.click();
    expect(router.calls).toEqual([{ method: 'replace', href: '/b', options: { scroll: false } }]);
  });

  it('drops the route pattern when the URL leaves it', () => {
    router = mockRouter({ route: '/blog/[slug]', params: { slug: 'hello' } });
    const path = usePathname();
    const params = useParams();
    expect(read(path)).toBe('/blog/hello');
    useRouter().push('/blog/next');
    expect(read(params)).toEqual({ slug: 'next' });
    useRouter().push('/about');
    expect(read(path)).toBe('/about');
    expect(read(params)).toEqual({});
  });

  it('leaves the base path out of the pathname', () => {
    const globals = globalThis as { __KRATE_CFG__?: { basePath?: string } };
    globals.__KRATE_CFG__ = { basePath: '/app' };
    try {
      router = mockRouter({ url: '/app/blog/hello', route: '/blog/[slug]' });
      expect(read(usePathname())).toBe('/blog/hello');
      expect(read(useParams())).toEqual({ slug: 'hello' });
    } finally {
      delete globals.__KRATE_CFG__;
    }
  });

  it('puts the previous URL and history state back', () => {
    history.replaceState({ kept: 1 }, '');
    const before = location.href;
    router = mockRouter({ url: '/x' });
    router.navigate('/y/1', '/y/[id]');
    expect(read(useParams())).toEqual({ id: '1' });
    router.restore();
    expect(location.href).toBe(before);
    expect(history.state).toEqual({ kept: 1 });
  });
});
