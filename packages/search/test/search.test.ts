// @vitest-environment happy-dom
import { afterEach, expect, test, vi } from 'vitest';
import { createSearch, invalidateSearch } from '../src';

afterEach(() => {
  vi.unstubAllGlobals();
  document.head.innerHTML = '';
});
const docs = [
  { title: 'Signals guide', content: 'createSignal', path: '/fr/', filters: { language: ['fr'] } },
  { title: 'createSignal', content: 'reactive state', path: '/en/', filters: { language: ['en'] } },
  {
    title: 'Runtime',
    section: 'createSignal',
    content: 'read state',
    path: '/en/runtime/#signal',
    filters: { language: ['en'] },
  },
  { title: 'Danger', content: 'createSignal', path: '//remote.invalid' },
];
test('discovers a base-aware index, filters before limiting and ranks sections and symbols', async () => {
  document.head.innerHTML =
    '<meta name="krate-search" data-engine="json" content="/v1/docs/data/search-index.json">';
  const get = vi.fn(async () => Response.json(docs));
  vi.stubGlobal('fetch', get);
  const client = createSearch({ public: { synonyms: { observable: ['signal'] } } });
  expect(get).not.toHaveBeenCalled();
  await Promise.all([client.preload(), client.preload()]);
  expect(get).toHaveBeenCalledTimes(1);
  expect(get.mock.calls[0][0]).toBe('/v1/docs/data/search-index.json');
  expect(
    (await client.query('create signal', { filters: { language: 'en' }, limit: 2 })).map((h) => h.id),
  ).toEqual(['public:/en/', 'public:/en/runtime/#signal']);
  expect((await client.query('singal'))[0].title).toBe('createSignal');
  expect((await client.query('observable')).length).toBeGreaterThan(0);
  expect(client.inspect().records).toBe(3);
});
test('falls back from unavailable Pagefind without silently dropping sort', async () => {
  vi.stubGlobal('fetch', async () => Response.json(docs));
  const client = createSearch({ public: { engine: 'pagefind', pagefind: '/missing/' } });
  expect(await client.query('state')).toHaveLength(2);
  await expect(client.query('state', { sort: { date: 'asc' } })).rejects.toThrow();
});
test('isolates partial failures and retries one provider without running remote commands', async () => {
  let failed = true;
  const get = vi.fn(async (_: string, init: RequestInit) => {
    const { source } = JSON.parse(String(init.body));
    if (source === 'broken' && failed) throw new Error('Invalid search payload');
    return Response.json({ results: [{ kind: 'command', command: 'x', href: '/ok', title: 'Test' }] });
  });
  vi.stubGlobal('fetch', get);
  const run = vi.fn();
  const client = createSearch({
    public: false,
    private: { endpoint: '/api/search', sources: ['ok', 'broken'] },
    commands: () => [{ title: 'Test', id: 'x', run }],
    debounce: 0,
  });
  await client.update('test');
  expect(client.groups().map((g) => g.failed)).toEqual([false, false, true]);
  client.run('ok:/ok');
  expect(run).not.toHaveBeenCalled();
  client.run('commands:x');
  expect(run).toHaveBeenCalledOnce();
  failed = false;
  await client.retry('broken');
  expect(get).toHaveBeenCalledTimes(3);
  expect(client.results()).toHaveLength(3);
});
test('clears private results on session change and pagehide even if old requests finish late', async () => {
  let resolve!: (response: Response) => void;
  const old = new Promise<Response>((r) => {
    resolve = r;
  });
  let notify!: () => void;
  const started = new Promise<void>((r) => {
    notify = r;
  });
  let n = 0;
  vi.stubGlobal('fetch', async () => {
    if (++n === 2) {
      notify();
      return old;
    }
    return Response.json({ results: n === 1 ? [{ title: 'one', href: '/one' }] : [] });
  });
  const client = createSearch({
    public: false,
    private: { endpoint: '/api/search', sources: ['projects'] },
    debounce: 0,
  });
  const cleanup = client.listen();
  await client.update('test');
  expect(client.results()).toHaveLength(1);
  invalidateSearch();
  expect(client.results()).toEqual([]);
  await started;
  await client.invalidate();
  resolve(Response.json({ results: [{ title: 'late', href: '/late' }] }));
  window.dispatchEvent(new Event('pagehide'));
  await client.invalidate();
  expect(client.results()).toEqual([]);
  cleanup();
});

test('operators narrow the configured sources and local commands never reach the server', async () => {
  const fetcher = vi.fn();
  vi.stubGlobal('fetch', fetcher);
  const client = createSearch({
    commands: () => [{ title: 'Change theme', id: 'theme', run: () => {} }],
    private: { endpoint: '/api/search', sources: ['projects'] },
    sources: ['commands'],
  });
  expect((await client.query('>theme'))[0].highlights).toEqual([[7, 12]]);
  expect(await client.query('in:projects secret', { sources: ['projects'] })).toEqual([]);
  expect(fetcher).not.toHaveBeenCalled();
});

test('preserves selected results as slower groups arrive and clears commands when hidden', async () => {
  let resolve!: (response: Response) => void;
  const waiting = new Promise<Response>((r) => {
    resolve = r;
  });
  vi.stubGlobal('fetch', () => waiting);
  const client = createSearch({
    commands: () => [{ title: 'Test', id: 't', run: () => {} }],
    scopes: { '/': ['public'] },
  });
  const cleanup = client.listen();
  const done = client.update('test');
  expect(client.selected()).toBe('commands:t');
  resolve(Response.json([{ title: 'Test', path: '/test', content: '' }]));
  await done;
  expect(client.results().map((r) => r.id)).toEqual(['public:/test', 'commands:t']);
  expect(client.selected()).toBe('commands:t');
  window.dispatchEvent(new Event('pagehide'));
  expect(client.results().map((r) => r.id)).toEqual(['public:/test']);
  cleanup();
});
