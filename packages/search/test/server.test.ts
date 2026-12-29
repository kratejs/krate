import { expect, test } from 'vitest';
import { createSearchHandler } from '../src/server';

const sessions = new Map([
  ['a', { workspace: 'one', billing: false }],
  ['b', { workspace: 'two', billing: true }],
]);
const handler = createSearchHandler({
  context: (request) => sessions.get(request.headers.get('cookie') || ''),
  policies: { member: (ctx) => !!ctx.workspace, billing: (ctx) => ctx.billing, deny: () => false },
  routes: [
    {
      title: 'Dashboard',
      href: '/app',
      policy: 'member',
      children: [{ title: 'Billing', href: '/app/billing', policy: 'billing', keywords: ['invoices'] }],
    },
    { title: 'No policy', href: '/none' },
    {
      title: 'Hidden',
      href: '/hidden',
      policy: 'deny',
      children: [{ title: 'Billing bypass', href: '/bypass', policy: 'billing' }],
    },
  ],
  providers: {
    projects: {
      permission: 'member',
      filters: ['kind'],
      search: ({ context }) => [
        { title: context.workspace, href: '/project', secret: 'SENTINEL' },
        { title: 'bad', href: '/\\bad' },
        { title: 'bad', href: 'javascript:alert(1)' },
      ],
    },
    broken: {
      permission: 'member',
      search: () => {
        throw new Error('SENTINEL');
      },
    },
  },
});
function request(cookie: string, source: string, query: string, extra = {}) {
  return new Request('https://site.test/api/search', {
    method: 'POST',
    headers: { cookie, 'content-type': 'application/json' },
    body: JSON.stringify({ query, source, ...extra }),
  });
}
test('denies guests, inherited policies, forged fields and revoked sessions', async () => {
  for (const cookie of ['', 'a']) {
    const response = await handler(request(cookie, 'routes', 'billing'));
    expect(response.headers.get('cache-control')).toBe('private, no-store');
    expect(await response.json()).toEqual({ results: [], failed: false });
  }
  expect((await (await handler(request('b', 'routes', 'billing'))).json()).results).toEqual([
    { title: 'Billing', href: '/app/billing' },
  ]);
  for (const extra of [
    { workspace: 'two' },
    { roles: ['billing'] },
    { filters: { workspace: 'two' } },
    { limit: 100 },
    { query: 'a'.repeat(161) },
    { source: 'constructor' },
    { source: 'missing' },
  ]) {
    expect((await handler(request('a', 'projects', 'secret', extra))).status).toBe(400);
  }
  const replies = await Promise.all(
    ['a', 'b'].map(async (cookie) => (await handler(request(cookie, 'projects', 'test'))).json()),
  );
  expect(replies.map((r) => r.results)).toEqual([
    [{ title: 'one', href: '/project' }],
    [{ title: 'two', href: '/project' }],
  ]);
  sessions.set('revoked', { workspace: 'two', billing: true });
  expect((await (await handler(request('revoked', 'routes', 'invoices'))).json()).results).toHaveLength(1);
  sessions.delete('revoked');
  expect((await (await handler(request('revoked', 'routes', 'invoices'))).json()).results).toEqual([]);
  expect(await (await handler(request('a', 'broken', 'secret'))).text()).not.toContain('SENTINEL');
});

test('aborting a request stops the provider and caps concurrent work', async () => {
  let notify!: () => void;
  const started = new Promise<void>((r) => {
    notify = r;
  });
  let stopped = false;
  const post = createSearchHandler({
    concurrency: 1,
    context: () => true,
    policies: { read: () => true },
    providers: {
      test: {
        permission: 'read',
        search: ({ signal }) =>
          new Promise((resolve) => {
            signal.addEventListener('abort', () => {
              stopped = true;
              resolve([]);
            });
            notify();
          }),
      },
    },
  });
  const abort = new AbortController();
  const pending = post(new Request(request('a', 'test', 'query'), { signal: abort.signal }));
  await started;
  expect((await post(request('a', 'test', 'query'))).status).toBe(429);
  abort.abort();
  expect((await pending).status).toBe(503);
  expect(stopped).toBe(true);
});

test('rejects sibling origins and cancels a pending body on disconnect', async () => {
  const sibling = request('a', 'projects', 'test');
  sibling.headers.set('sec-fetch-site', 'same-site');
  expect((await handler(sibling)).status).toBe(403);
  const controller = new AbortController();
  let stopped = false;
  const stream = new ReadableStream({
    cancel() {
      stopped = true;
    },
  });
  const result = handler(
    new Request('https://site.test/api/search', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      signal: controller.signal,
      body: stream,
      duplex: 'half',
    } as RequestInit),
  );
  controller.abort();
  expect((await result).status).toBe(503);
  expect(stopped).toBe(true);
});
