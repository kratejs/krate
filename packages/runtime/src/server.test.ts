import { describe, it, expect, vi } from 'vitest';
import { AsyncLocalStorage } from 'node:async_hooks';
import { installRenderStore, withCacheScope, type CacheScope } from './cache-scope';
import { clientBoundary, jsx, lazy, renderToString, renderToStringAsync, Script, Style } from './server';
import { takeHead } from './head-tags';
import { createContext } from './context';
import { Slot } from './class-helpers';
import { useActionState } from './react-server';
import { __krateAction } from './actions';

describe('renderToString', () => {
  it('renders nested elements and escapes text', () => {
    const node = jsx('div', { class: 'x', children: [jsx('span', { children: 'a & b' })] });
    expect(renderToString(node)).toBe('<div class="x"><span>a &amp; b</span></div>');
  });

  it('rejects invalid spread attribute names on native and custom tags', () => {
    for (const tag of ['div', 'my-tag']) {
      const props = { 'x onclick': 'bad', 'x="y': true, 'a/b': 'bad', 'data-é': 'safe', 'xml:lang': 'en' };
      expect(renderToString(jsx(tag, props))).toBe(`<${tag} data-é="safe" xml:lang="en"></${tag}>`);
    }
  });

  it('drops event and internal props', () => {
    const node = jsx('button', { onClick: () => {}, children: 'x' });
    expect(renderToString(node)).toBe('<button>x</button>');
  });

  it('blocks javascript: URLs and drops reserved props', () => {
    const html = renderToString(jsx('a', { href: 'javascript:alert(1)', ref: {}, key: 'k', children: 'x' }));
    expect(html).toContain('href="javascript:throw new Error(');
    expect(html).not.toContain(' ref=');
    expect(html).not.toContain(' key=');
  });
});

describe('Script and Style built-ins', () => {
  // A <Script> in an async (SSR) layout came out as escaped text without its attributes.
  it('render real elements with every attribute', async () => {
    async function Layout() {
      return jsx('body', {
        children: [jsx(Script, { src: 'https://a.test/s.js?a=1&b=2', 'data-website-id': 'w1', 'data-do-not-track': 'true', defer: true, strategy: 'afterInteractive' })],
      });
    }
    expect(await renderToStringAsync(jsx(Layout, {}))).toBe(
      '<body><script src="https://a.test/s.js?a=1&amp;b=2" data-website-id="w1" data-do-not-track="true" defer></script></body>',
    );
  });

  it('keep inline code as raw text', () => {
    expect(renderToString(jsx(Script, { id: 'ld', type: 'application/ld+json', children: '{"a":"<b>"}' }))).toBe(
      '<script id="ld" type="application/ld+json">{"a":"<b>"}</script>',
    );
    expect(renderToString(jsx(Style, { children: 'a > b { color: red }' }))).toBe('<style>a > b { color: red }</style>');
  });
});

describe('server actions', () => {
  it('of useActionState are the target of the form before it hydrates', () => {
    const save = __krateAction('a1');
    const Page = () => {
      const [state, action] = useActionState(save, 'none');
      return jsx('form', { action, children: state });
    };
    const html = renderToString(jsx(Page, {}));
    expect(html).toMatch(/^<form action="\/__krate\/action\/a1\?__krate_args=%5B%22none%22%5D" [^>]*method="post"/);
    expect(html).toContain('>none</form>');
    const Client = () => jsx('form', { action: useActionState(() => 1, 0)[1] });
    expect(renderToString(jsx(Client, {}))).not.toContain('action=');
  });

  it('of useActionState keep what an inline action captured, and the permalink', () => {
    const target = (action: unknown, permalink?: string) => {
      const html = renderToString(jsx('form', { action: useActionState(action, { error: '' }, permalink)[1] }));
      const url = /action="([^"]+)"/.exec(html)?.[1];
      return url ? new URL(url.replace(/&amp;/g, '&'), 'http://x').searchParams : undefined;
    };
    const save = (actionUrl: string, bound: unknown[]) => Object.assign(() => {}, { actionUrl, $$krateAction: 'a1', $$krateBound: bound });
    const inline = target(save('/__krate/action/a1?__krate_args=%5B%22k1.X%22%5D', ['k1.X']), '/todos/');
    expect(JSON.parse(inline!.get('__krate_args')!)).toEqual(['k1.X', { error: '' }]);
    expect(inline!.get('__krate_return')).toBe('/todos/');
    expect(target(save('/__krate/action/a1', []), '//evil.example')!.has('__krate_return')).toBe(false);
    expect(target(save('/__krate/action/a1', ['row-1']))).toBeUndefined();
  });

  it('renders a formAction function as a POST submit endpoint', () => {
    const action = Object.assign(() => {}, {
      actionUrl: '/__krate/action/a456',
    });
    const html = renderToString(jsx('button', { formAction: action, children: 'go' }));
    expect(html).toContain('formaction="/__krate/action/a456"');
    expect(html).toContain('formmethod="post"');
    expect(html).toContain('data-krate-action');
  });

  it('seals the arguments a server action was bound to into its URL', () => {
    const prev = process.env.KRATE_ACTION_SECRET;
    process.env.KRATE_ACTION_SECRET = 'test-secret';
    try {
      const bound = Object.assign(() => {}, {
        actionUrl: '/__krate/action/a789',
        $$krateAction: 'a789',
        $$krateBound: ['row-1'],
      });
      const html = renderToString(jsx('form', { action: bound }));
      const other = renderToString(jsx('form', { action: bound }));
      expect(html).toMatch(/action="\/__krate\/action\/a789\?__krate_bound=k1\.[A-Za-z0-9_%-]+"/);
      expect(html).not.toContain('row-1');
      expect(html).not.toBe(other);
      const inline = Object.assign(() => {}, { actionUrl: '/__krate/action/a789?__krate_args=k1.X', $$krateAction: 'a789', $$krateBound: [1] });
      expect(renderToString(jsx('form', { action: inline }))).toContain('action="/__krate/action/a789?__krate_args=k1.X"');
      const unbound = Object.assign(() => {}, { actionUrl: '/__krate/action/a789', $$krateAction: 'a789', $$krateBound: [] });
      expect(renderToString(jsx('form', { action: unbound }))).toContain('action="/__krate/action/a789" data-krate-action');
    } finally {
      if (prev === undefined) delete process.env.KRATE_ACTION_SECRET;
      else process.env.KRATE_ACTION_SECRET = prev;
    }
  });
});

describe('clientBoundary', () => {
  // The render callback stands in for the Preact render module: it echoes the
  // serialized props so the test sees exactly what travels to the client.
  const render = (_c: unknown, props: Record<string, unknown>) => `<i>${JSON.stringify(props)}</i>`;
  // islandOf reads the first island's opening comment: module, export, chunk
  // and props.
  const islandOf = (html: string) => JSON.parse(html.match(/<!--krate-island:(.*?)-->/s)![1]);
  const propsOf = (html: string) => islandOf(html).p;
  // slotRender renders like the Preact module: each slot token (children, a
  // JSX prop) inside the component's own markup, where the slot element goes.
  const slotRender = (_c: unknown, props: Record<string, any>) => {
    const slot = (v: unknown) => (typeof v === 'string' ? v : v && typeof v === 'object' && typeof (v as any).__krateSlotHTML === 'string' ? (v as any).__krateSlotHTML : '');
    return `<div>${slot(props.menu)}${slot(props.__krateChildren)}</div>`;
  };

  it('renders a stateless component as plain HTML without an island', async () => {
    const Icon = clientBoundary('m1', 'Icon', '/c.js', function Icon() { return null; }, render, false) as any;
    const html = await renderToStringAsync(jsx(Icon, { size: 4 }));
    expect(html).toBe('<i>{"size":4}</i>');
  });

  it('names the package and the fix when a package component gets a function prop', async () => {
    const Renderer = clientBoundary('m9', 'Renderer', '/c.js', function Renderer() { return null; }, render, false, false, 'doc-kit') as any;
    const Note = () => null;
    await expect(renderToStringAsync(jsx(Renderer, { components: { Note } }))).rejects.toThrow(
      /Prop `components\.Note` passed to <Renderer> from the package "doc-kit" is a function.*Copy <Renderer> into your project/s,
    );
    const Plain = clientBoundary('m10', 'Plain', '/c.js', function Plain() { return null; }, render, false) as any;
    await expect(renderToStringAsync(jsx(Plain, { onPick: Note }))).rejects.toThrow(/passed to client component <Plain> is a function/);
  });

  it('puts a stateful component between island comments with its props, with no element of its own', async () => {
    const Box = clientBoundary('m2', 'Box', '/c.js', function Box() { return null; }, render) as any;
    const html = await renderToStringAsync(jsx(Box, { id: 'x' }));
    expect(islandOf(html)).toEqual({ m: 'm2', e: 'Box', s: '/c.js', i: expect.stringMatching(/^[0-9a-z]{7}_\d+$/), p: { id: 'x' } });
    expect(html).toBe(`<!--krate-island:${JSON.stringify(islandOf(html))}--><i>{"id":"x"}</i><!--/krate-island-->`);
    expect(html).not.toContain('<krate-island');
    expect(html).not.toContain('data-krate-props');
  });

  it('gives every island of a render its own useId prefix, by component and occurrence', async () => {
    installRenderStore(new AsyncLocalStorage<CacheScope>());
    const seen: Array<string | undefined> = [];
    const spy = (_c: unknown, props: Record<string, unknown>, _ch: unknown, _f: unknown, _cap: unknown, ids?: string) => {
      seen.push(ids);
      return `<i>${JSON.stringify(props)}</i>`;
    };
    const A = clientBoundary('ma', 'Menu', '/a.js', function Menu() { return null; }, spy) as any;
    const B = clientBoundary('mb', 'Menu', '/b.js', function Menu() { return null; }, spy) as any;
    const page = () => [jsx(A, { n: 1 }), jsx(A, { n: 2 }), jsx(B, { n: 3 })];
    const first = await withCacheScope('/p', () => renderToStringAsync(page() as any));
    const again = await withCacheScope('/p', () => renderToStringAsync(page() as any));
    const ids = (html: string) => [...html.matchAll(/<!--krate-island:(.*?)-->/g)].map((m) => JSON.parse(m[1]).i);
    expect(new Set(ids(first.result)).size).toBe(3);
    // The prefix is the one the render got, and a new render numbers again from the start.
    expect(seen.slice(0, 3)).toEqual(ids(first.result));
    expect(ids(again.result)).toEqual(ids(first.result));
    expect(ids(first.result)[0].endsWith('_0')).toBe(true);
    expect(ids(first.result)[1].endsWith('_1')).toBe(true);
    expect(ids(first.result)[2].endsWith('_0')).toBe(true);
  });

  it('writes the React key of a keyed island into its marker, not into its props', async () => {
    installRenderStore(new AsyncLocalStorage<CacheScope>());
    const Card = clientBoundary('mk', 'Card', '/k.js', function Card() { return null; }, render) as any;
    const rows = (ids: string[]) => ids.map((id) => jsx(Card, { item: id }, id));
    const html = (await withCacheScope('/k', () => renderToStringAsync(rows(['a', 'b', 'c']) as any))).result;
    const islands = [...html.matchAll(/<!--krate-island:(.*?)-->/g)].map((m) => JSON.parse(m[1]));
    expect(islands.map((i) => i.k)).toEqual(['a', 'b', 'c']);
    expect(islands.map((i) => i.p)).toEqual([{ item: 'a' }, { item: 'b' }, { item: 'c' }]);
    // A key left in props (createElement) is read the same way and not sent as a prop.
    const viaProps = await renderToStringAsync(jsx(Card, { item: 'z', key: 'z' }));
    expect(islandOf(viaProps).k).toBe('z');
    expect(islandOf(viaProps).p).toEqual({ item: 'z' });
    // The useId prefix follows the key, so a row keeps it when rows before it go.
    const after = (await withCacheScope('/k', () => renderToStringAsync(rows(['b', 'c']) as any))).result;
    const prefixes = (h: string) => [...h.matchAll(/<!--krate-island:(.*?)-->/g)].map((m) => JSON.parse(m[1]).i);
    expect(prefixes(after)).toEqual(prefixes(html).slice(1));
    expect(new Set(prefixes(html)).size).toBe(3);
    // An unkeyed island has no k.
    expect('k' in islandOf(await renderToStringAsync(jsx(Card, { item: 'u' })))).toBe(false);
  });

  it('writes the React key of a keyed real-React island as data-key', async () => {
    const Row = clientBoundary('mr', 'Row', '/r.js', function Row() { return null; }, render, true, true) as any;
    const html = await renderToStringAsync(jsx(Row, { n: 1 }, 'r"1'));
    expect(html).toContain('data-key="r&quot;1"');
  });

  it('throws at once, naming the export, when server code calls a client export as a function', async () => {
    const parseTheme = clientBoundary('mc', 'parseTheme', '/c.js', function parseTheme() { return null; }, render) as any;
    // A synchronous throw: a rejected promise nobody awaits would crash the renderer.
    let thrown: unknown;
    let result: unknown;
    try {
      result = parseTheme('dark|1');
    } catch (e) {
      thrown = e;
    }
    expect(result).toBeUndefined();
    expect(String(thrown)).toContain('Attempted to call parseTheme() from the server but parseTheme is on the client');
    expect(String(thrown)).toContain('without "use client"');
    const Def = clientBoundary('md', 'default', '/c.js', function Panel() { return null; }, render) as any;
    expect(() => Def({})).toThrow('Attempted to call Panel() from the server');
    // Rendering it as a component still works.
    expect(await renderToStringAsync(jsx(parseTheme, { a: 1 }))).toContain('<!--krate-island:');
  });

  it('passes non-function exports of a client module through unchanged', () => {
    expect(clientBoundary('me', 'LIMIT', '/c.js', 10, render)).toBe(10);
    const cfg = { a: 1 };
    expect(clientBoundary('mf', 'cfg', '/c.js', cfg, render)).toEqual({ a: 1 });
  });

  it('keeps an element and a props script for a real-React island', async () => {
    const Box = clientBoundary('m22', 'Box', '/c.js', function Box() { return null; }, render, true, true) as any;
    const html = await renderToStringAsync(jsx(Box, { id: 'x' }));
    expect(html).toMatch(/^<script type="application\/json" data-krate-props>[^<]*<\/script><krate-island /);
    expect(html).toContain('data-module="m22"');
    expect(html).not.toContain('<!--krate-island');
  });

  it('sends children as a tree, not HTML, when asked to (real-React islands)', async () => {
    const Box = clientBoundary('m7', 'Box', '/c.js', function Box() { return null; }, render, true, true) as any;
    const html = await renderToStringAsync(jsx(Box, { children: jsx('mesh', { position: [1, 2, 3] }) }));
    expect(html).toContain('__krateTree');
    expect(html).not.toContain('__krateChildren');
  });

  it('wraps the members of a namespace export under dotted names', async () => {
    const ns = clientBoundary('m3', 'Dialog', '/c.js', { Root() { return null; }, helper() { return 1; } }, render) as any;
    expect(typeof ns.Root).toBe('function');
    expect(ns.helper()).toBe(1);
    const html = await renderToStringAsync(jsx(ns.Root, {}));
    expect(islandOf(html).e).toBe('Dialog.Root');
  });

  it('keeps nested client components in the parent tree so they can share context', async () => {
    const ns = clientBoundary('m4', 'Dialog', '/c.js', { Root() { return null; }, Trigger() { return null; } }, render) as any;
    const html = await renderToStringAsync(
      jsx(ns.Root, { children: [jsx('div', { children: jsx(ns.Trigger, { id: 't', children: 'Open' }) })] }),
    );
    const data = propsOf(html);
    expect(data.__krateChildren).toBeUndefined();
    expect(data.__krateTree).toEqual([
      { $: 'e', t: 'div', p: {}, c: [{ $: 'c', m: 'm4', e: 'Dialog.Trigger', s: '/c.js', p: { id: 't' }, c: ['Open'] }] },
    ]);
  });

  it('hydrates a stateless parent when a nested component has state', async () => {
    const Wrap = clientBoundary('m5', 'Wrap', '/c.js', function Wrap() { return null; }, render, false) as any;
    const Inner = clientBoundary('m5', 'Inner', '/c.js', function Inner() { return null; }, render, true) as any;
    const html = await renderToStringAsync(jsx(Wrap, { children: [jsx(Inner, {})] }));
    expect(html).toContain('<!--krate-island:');
  });

  it('adopts server children it rendered instead of sending them again as HTML', async () => {
    const Box = clientBoundary('m6', 'Box', '/c.js', function Box() { return null; }, slotRender) as any;
    const html = await renderToStringAsync(jsx(Box, { children: jsx('b', { children: 'note' }) }));
    expect(html.match(/<b>note<\/b>/g)).toHaveLength(1);
    const data = propsOf(html);
    expect(Object.keys(data)).toEqual(['__krateChildren']);
    expect(data.__krateChildren).toEqual({ __krateSlotRef: expect.stringMatching(/^[0-9a-z]+$/) });
    expect(html).not.toContain('data-props=');
    expect(html).toMatch(/^<!--krate-island:[^>]*--><div><!--krate-slot:[0-9a-z]+--><b>note<\/b><!--\/krate-slot:[0-9a-z]+--><\/div><!--\/krate-island-->$/);
  });

  it('puts adopted server children straight into the component element between comment markers', async () => {
    const Button = clientBoundary('m20', 'Button', '/c.js', function Button() { return null; }, (_c, props: any) => `<button class="has-[>svg]:px-4">${props.__krateChildren}</button>`) as any;
    const html = await renderToStringAsync(jsx(Button, { children: [jsx('svg', { class: 'size-5' }), ' Sign in'] }));
    const id = propsOf(html).__krateChildren.__krateSlotRef;
    expect(html).toContain(`<button class="has-[>svg]:px-4"><!--krate-slot:${id}--><svg class="size-5"></svg> Sign in<!--/krate-slot:${id}--></button>`);
    expect(html).not.toContain('krate-children');
  });

  it('leaves no slot markers in a component without an island', async () => {
    const Icon = clientBoundary('m21', 'Icon', '/c.js', function Icon() { return null; }, (_c, props: any) => `<span>${props.__krateChildren}</span>`, false) as any;
    const html = await renderToStringAsync(jsx(Icon, { children: jsx('b', { children: 'x' }) }));
    expect(html).toBe('<span><b>x</b></span>');
  });

  it('sends server children as HTML when the component did not render them', async () => {
    const Closed = clientBoundary('m13', 'Closed', '/c.js', function Closed() { return null; }, () => '<div></div>') as any;
    const html = await renderToStringAsync(jsx(Closed, { children: jsx('b', { children: 'later' }), menu: jsx('i', { children: 'm' }) }));
    expect(propsOf(html)).toEqual({ menu: { __krateSlotHTML: '<i>m</i>' }, __krateChildren: '<b>later</b>' });
  });

  it('adopts a JSX prop slot it rendered', async () => {
    const Shell = clientBoundary('m14', 'Shell', '/c.js', function Shell() { return null; }, slotRender) as any;
    const html = await renderToStringAsync(jsx(Shell, { menu: jsx('a', { id: 'who', children: 'Ada' }) }));
    expect(html.match(/id="who"/g)).toHaveLength(1);
    expect(propsOf(html).menu).toEqual({ __krateSlotRef: expect.stringMatching(/^[0-9a-z]+$/) });
  });

  it('puts the props of an island nested under client providers in the document once', async () => {
    const Providers = clientBoundary('m15', 'Providers', '/p.js', function Providers() { return null; }, slotRender) as any;
    const Frame = clientBoundary('m16', 'Frame', '/f.js', function Frame() { return null; }, slotRender) as any;
    const Grid = clientBoundary('m17', 'Grid', '/g.js', function Grid() { return null; }, () => '<ul></ul>') as any;
    const big = 'x'.repeat(50_000);
    async function Outer(p: any) { await Promise.resolve(); return jsx('section', { children: p.children }); }
    const AppShell = (p: any) => jsx(Frame, { menu: jsx('a', { children: 'menu' }), children: p.children });
    async function Inner() { await Promise.resolve(); return jsx('article', { children: jsx(Grid, { rows: big }) }); }
    const html = await renderToStringAsync(
      jsx(Providers, { children: jsx(AppShell, { children: jsx(Outer, { children: jsx(Inner, {}) }) }) }),
    );
    expect(html.split(big)).toHaveLength(2);
    expect(html.match(/<!--krate-island:/g)).toHaveLength(3);
    expect(html.match(/<!--\/krate-island-->/g)).toHaveLength(3);
    expect(html.match(/>menu</g)).toHaveLength(1);
    expect(html.length).toBeLessThan(big.length + 2_000);
  });

  it('escapes props so a value cannot end the island comment', async () => {
    const Box = clientBoundary('m18', 'Box', '/c.js', function Box() { return null; }, () => '<p></p>') as any;
    const evil = '</script><script>alert(1)</script><!-- --> --!> ---> -';
    const html = await renderToStringAsync(jsx(Box, { s: evil, n: -1 }));
    expect(html).not.toContain('<script');
    // One comment opens the island and one closes it; nothing in between ends it early.
    expect(html.match(/-->/g)).toHaveLength(2);
    expect(html.match(/<!--/g)).toHaveLength(2);
    const open = html.slice(4, html.indexOf('-->'));
    expect(open).not.toMatch(/--|>/);
    expect(propsOf(html)).toEqual({ s: evil, n: -1 });
  });

  it('hands an asChild component its server-component child as an element it can clone', async () => {
    const Trigger = clientBoundary('m8', 'Trigger', '/c.js', function Trigger() { return null; }, render) as any;
    const Avatar = clientBoundary('m9', 'Avatar', '/a.js', function Avatar() { return null; }, render) as any;
    async function Button(p: any) {
      await Promise.resolve();
      return jsx('button', { 'data-slot': 'button', ...p });
    }
    const html = await renderToStringAsync(
      jsx(Trigger, { asChild: true, children: jsx(Button, { 'aria-label': 'Account', children: [jsx(Avatar, { n: 1 }), 'Ada'] }) }),
    );
    const data = propsOf(html);
    expect(data.__krateChildren).toBeUndefined();
    expect(data.__krateTree).toEqual([
      {
        $: 'e', t: 'button', p: { 'data-slot': 'button', 'aria-label': 'Account' },
        c: [{ $: 'c', m: 'm9', e: 'Avatar', s: '/a.js', p: { n: 1 }, c: [] }, 'Ada'],
      },
    ]);
    expect(html.match(/<!--krate-island:/g)).toHaveLength(1);
  });

  it('runs the server child of an asChild component nested in a client tree', async () => {
    const ns = clientBoundary('m10', 'Menu', '/c.js', { Root() { return null; }, Trigger() { return null; } }, render) as any;
    const Inner = () => jsx('b', { children: 'deep' });
    const Button = (p: any) => jsx('button', { id: 'b', children: [jsx(Inner, {}), p.children] });
    const html = await renderToStringAsync(
      jsx(ns.Root, { children: jsx(ns.Trigger, { asChild: true, children: jsx(Button, { children: 'go' }) }) }),
    );
    const [trigger] = propsOf(html).__krateTree;
    expect(trigger.p).toEqual({ asChild: true });
    // Only the top of the child is run; deeper server components stay
    // server-rendered, adopted from the document by id.
    expect(trigger.c).toEqual([{ $: 'e', t: 'button', p: { id: 'b' }, c: [{ $: 'h', r: expect.any(String) }, 'go'] }]);
    expect(html.match(/<b>deep<\/b>/g)).toHaveLength(1);
  });

  it('keeps server children as HTML without asChild', async () => {
    const ns = clientBoundary('m11', 'Menu', '/c.js', { Root() { return null; }, Trigger() { return null; } }, render) as any;
    const Button = () => jsx('button', { children: 'go' });
    const html = await renderToStringAsync(jsx(ns.Root, { children: jsx(ns.Trigger, { children: jsx(Button, {}) }) }));
    expect(propsOf(html).__krateTree[0].c).toEqual([{ $: 'h', r: expect.any(String) }]);
    // A tree slot the component did not render travels as HTML.
    const Closed = clientBoundary('m19', 'Menu', '/c.js', { Root() { return null; }, Trigger() { return null; } }, () => '<div></div>') as any;
    const closed = await renderToStringAsync(jsx(Closed.Root, { children: jsx(Closed.Trigger, { children: jsx(Button, {}) }) }));
    expect(propsOf(closed).__krateTree[0].c).toEqual([{ $: 'h', h: '<button>go</button>' }]);
  });

  it('warns when an asChild child can only be sent as HTML', async () => {
    const Trigger = clientBoundary('m12', 'RawTrigger', '/c.js', function RawTrigger() { return null; }, render) as any;
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      await renderToStringAsync(jsx(Trigger, { asChild: true, children: { __raw: '<a>x</a>' } }));
      expect(warn).toHaveBeenCalledWith(expect.stringContaining('<RawTrigger asChild> received a child rendered to HTML'));
    } finally {
      warn.mockRestore();
    }
  });
});

describe('lazy', () => {
  it('renders the loaded component in place on the server', async () => {
    const Draw = lazy(() => Promise.resolve({ default: (p: { n: number; children?: unknown }) => jsx('p', { id: 'd', children: ['n=' + p.n, p.children] }) }));
    const html = await renderToStringAsync(jsx('main', { children: jsx(Draw, { n: 2, children: jsx('b', { children: 'kid' }) }) }));
    expect(html).toBe('<main><p id="d">n=2<b>kid</b></p></main>');
  });

  it('accepts a loader that resolves to the component itself', async () => {
    const Hi = lazy(() => Promise.resolve(() => jsx('i', { children: 'hi' })));
    expect(await renderToStringAsync(jsx(Hi, {}))).toBe('<i>hi</i>');
  });
});

describe('Krate contexts on the server', () => {
  const Theme = createContext('light');
  const Name = () => jsx('b', { children: Theme.use() });

  it('reach the components below, one provider in another', async () => {
    const tree = () =>
      jsx('div', {
        children: [
          jsx(Name, {}),
          jsx(Theme.Provider as any, { value: 'dark', children: [jsx(Name, {}), jsx(Theme as any, { value: 'blue', children: jsx(Name, {}) }), jsx(Name, {})] }),
          jsx(Name, {}),
        ],
      });
    const html = '<div><b>light</b><b>dark</b><b>blue</b><b>dark</b><b>light</b></div>';
    expect(await renderToStringAsync(tree())).toBe(html);
    expect(renderToString(tree())).toBe(html);
  });

  it('do not leak between parallel async parts', async () => {
    const Late = async (props: { ms: number }) => {
      await new Promise((r) => setTimeout(r, props.ms));
      return jsx(Name, {});
    };
    const part = (value: string, ms: number) => jsx(Theme.Provider as any, { value, children: jsx(Late as any, { ms }) });
    expect(await renderToStringAsync(jsx('div', { children: [part('a', 20), part('b', 1), jsx(Name, {})] }))).toBe('<div><b>a</b><b>b</b><b>light</b></div>');
  });

  it('render the single child of a Slot with its props', async () => {
    const slot = () => jsx(Slot as any, { class: 'x', children: jsx('a', { href: '/', class: 'y', children: 'go' }) });
    expect(await renderToStringAsync(slot())).toBe('<a class="x y" href="/">go</a>');
    expect(renderToString(slot())).toBe('<a class="x y" href="/">go</a>');
  });
});

describe('React element types on the server', () => {
  const forwardRef = (render: (p: any, ref: any) => any) => ({ $$typeof: Symbol.for('react.forward_ref'), render });

  it('runs forwardRef, memo and Slot types, in sync and async renders', async () => {
    const Fwd = forwardRef((p, ref) => jsx('b', { 'data-ref': String(ref), children: p.children }));
    const Memo = { $$typeof: Symbol.for('react.memo'), type: Fwd };
    const Slot = Object.assign(forwardRef(() => null), { displayName: 'Slot.Slot' });
    const tree = jsx('div', {
      children: [
        jsx(Memo, { children: 'm' }),
        jsx(Slot, { className: 'x', 'data-slot': 'button', children: jsx('a', { className: 'y', href: '/h', children: 'go' }) }),
      ],
    });
    const want = '<div><b data-ref="null">m</b><a class="x y" data-slot="button" href="/h">go</a></div>';
    expect(renderToString(tree)).toBe(want);
    expect(await renderToStringAsync(tree)).toBe(want);
  });

  it('rejects an unknown element type instead of printing it as a tag', async () => {
    expect(() => renderToString(jsx({ nope: 1 } as any, {}))).toThrow(/Cannot render an element whose type is an object/);
    await expect(renderToStringAsync(jsx({ $$typeof: Symbol.for('react.portal') } as any, {}))).rejects.toThrow(/react\.portal/);
  });
});

describe('bare <meta> and <link> in a request-time render', () => {
  const page = (...kids: unknown[]) => jsx('main', { children: kids as never });

  it('are lifted out of the body into the head markers', async () => {
    const html = await renderToStringAsync(
      page(jsx('link', { rel: 'icon', href: '/favicon.ico' }), jsx('meta', { name: 'theme-color', content: '#fff' }), jsx('h1', { children: 'x' })),
    );
    const split = takeHead(html);
    expect(split.head).toContain('<link rel="icon" href="/favicon.ico">');
    expect(split.head).toContain('<meta name="theme-color" content="#fff">');
    expect(split.html).toBe('<main><h1>x</h1></main>');
  });

  it('stay in place for stylesheets without precedence, microdata, svg and noscript', () => {
    const html = renderToString(
      page(
        jsx('link', { rel: 'stylesheet', href: '/a.css' }),
        jsx('meta', { itemProp: 'name', content: 'n' }),
        jsx('svg', { children: jsx('meta', { name: 'x', content: 'y' }) }),
        jsx('noscript', { children: jsx('link', { rel: 'icon', href: '/n.ico' }) }),
      ),
    );
    expect(html).not.toContain('krate-head');
  });

  it('hoist a stylesheet that has a precedence, without the precedence attribute', () => {
    const split = takeHead(renderToString(page(jsx('link', { rel: 'stylesheet', href: '/a.css', precedence: 'default' }))));
    expect(split.head).toBe('<link rel="stylesheet" href="/a.css">');
  });
});

describe('class components from the server react module', () => {
  it('render once from their first state, by name and from the default export', async () => {
    const { Component, PureComponent, default: React } = await import('./react-server.js');
    class Named extends Component {
      state = { n: 1 };
      render() { return jsx('b', { children: `${this.props.label} ${this.state.n}` }); }
    }
    class Pure extends React.PureComponent {
      constructor(props: Record<string, unknown>) {
        super(props);
        this.state = { from: props.label };
      }
      render() { return jsx('i', { children: this.state.from }); }
    }
    expect(React.Component).toBe(Component);
    expect(new Pure({}) instanceof PureComponent).toBe(true);
    const tree = jsx('p', { children: [jsx(Named, { label: 'a' }), jsx(Pure, { label: 'c' })] });
    expect(renderToString(tree)).toBe('<p><b>a 1</b><i>c</i></p>');
    expect(await renderToStringAsync(tree)).toBe('<p><b>a 1</b><i>c</i></p>');
  });
});
