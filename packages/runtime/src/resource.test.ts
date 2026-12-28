import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createEffect, createRoot, createSignal, disposeAll } from './signal';
import { createResource } from './resource';
import { invalidateResources } from './resource-options';

const flush = () => vi.advanceTimersByTimeAsync(0);

/** A fetcher whose requests the test settles by hand. */
function manual<T = string>() {
  const calls: Array<{ source: any; signal: AbortSignal; ok(v: T): void; fail(e: unknown): void }> = [];
  const fetcher = (source: any, opts?: { signal?: AbortSignal }) =>
    new Promise<T>((ok, fail) => {
      calls.push({ source, signal: opts!.signal!, ok, fail });
    });
  return { calls, fetcher };
}

/** Runs fn as a component; the returned function unmounts it. */
function mount<T>(fn: () => T): [T, () => void] {
  return createRoot((dispose) => [fn(), dispose]);
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(async () => {
  disposeAll();
  await invalidateResources();
  vi.useRealTimers();
});

describe('createResource without options', () => {
  it('loads, reloads on a source change and keeps the old data meanwhile', async () => {
    const { calls, fetcher } = manual();
    const [id, setId] = createSignal(1);
    const [[user]] = mount(() => createResource(id, fetcher));
    expect([user(), user.loading, user.state]).toEqual([undefined, true, 'loading']);
    calls[0].ok('one');
    await flush();
    expect([user(), user.loading, user.state]).toEqual(['one', false, 'ready']);
    setId(2);
    await flush();
    expect(calls[0].signal.aborted).toBe(true);
    expect([calls[1].source, user(), user.loading]).toEqual([2, 'one', true]);
    calls[1].fail(new Error('no'));
    await flush();
    expect([user(), user.loading, user.state, (user.error as Error).message]).toEqual(['one', false, 'error', 'no']);
  });

  it('mutates and refetches', async () => {
    const { calls, fetcher } = manual();
    const [[user, { mutate, refetch }]] = mount(() => createResource(undefined, fetcher));
    calls[0].ok('a');
    await flush();
    mutate((v) => v + '!');
    expect(user()).toBe('a!');
    refetch();
    await flush();
    expect([user(), user.loading, user.state]).toEqual(['a!', true, 'refreshing']);
    calls[1].ok('b');
    await flush();
    expect(user()).toBe('b');
  });
});

describe('createResource with a key', () => {
  it('shares one request, the data and updates', async () => {
    const { calls, fetcher } = manual();
    const [[a, actions]] = mount(() => createResource(undefined, fetcher, { key: 'todos' }));
    const [[b]] = mount(() => createResource(undefined, fetcher, { key: ['todos'] }));
    expect(calls).toHaveLength(1);
    expect([a.loading, b.loading, b.state]).toEqual([true, true, 'loading']);
    calls[0].ok('list');
    await flush();
    expect([a(), b(), b.loading, b.state]).toEqual(['list', 'list', false, 'ready']);
    actions.mutate((v) => v + '+');
    expect(b()).toBe('list+');
    actions.refetch();
    await flush();
    expect([calls.length, b.loading, b.state]).toEqual([2, true, 'refreshing']);
    calls[1].ok('new');
    await flush();
    expect([a(), b()]).toEqual(['new', 'new']);
  });

  it('keeps an entry per source value and aborts what nobody reads', async () => {
    const { calls, fetcher } = manual();
    const [id, setId] = createSignal<unknown>({ id: 1, tab: 'x' });
    const [[user]] = mount(() => createResource(id, fetcher, { key: 'user' }));
    calls[0].ok('one');
    await flush();
    setId(2);
    await flush();
    // The old data stays while the new is loading, as without a key.
    expect([user(), user.loading, user.state]).toEqual(['one', true, 'loading']);
    setId(3);
    await flush();
    expect([calls[1].signal.aborted, calls[2].signal.aborted]).toEqual([true, false]);
    calls[2].ok('three');
    await flush();
    expect(user()).toBe('three');
    // An equal source value finds the first entry: no request, no loading.
    setId({ tab: 'x', id: 1 });
    await flush();
    expect([calls.length, user(), user.loading]).toEqual([3, 'one', false]);
  });

  it('shows cached data at once and refreshes it quietly when stale', async () => {
    const { calls, fetcher } = manual();
    const use = () => createResource(undefined, fetcher, { key: 'k', staleTime: 1000 });
    const [, unmount] = mount(use);
    calls[0].ok('old');
    await flush();
    unmount();
    await vi.advanceTimersByTimeAsync(500);
    const [[fresh], unmountFresh] = mount(use);
    expect([fresh(), fresh.loading, calls.length]).toEqual(['old', false, 1]);
    unmountFresh();
    await vi.advanceTimersByTimeAsync(600);
    const [[stale]] = mount(use);
    expect([stale(), stale.loading, stale.state, calls.length]).toEqual(['old', false, 'refreshing', 2]);
    calls[1].ok('new');
    await flush();
    expect([stale(), stale.state]).toEqual(['new', 'ready']);
  });

  it('drops an entry some time after the last reader is gone', async () => {
    const { calls, fetcher } = manual();
    const use = () => createResource(undefined, fetcher, { key: 'k', keepFor: 1000, staleTime: 1e9 });
    const [, unmountA] = mount(use);
    const [, unmountB] = mount(use);
    calls[0].ok('x');
    await flush();
    unmountA();
    await vi.advanceTimersByTimeAsync(5000);
    const [, unmountC] = mount(use);
    expect(calls).toHaveLength(1);
    unmountB();
    unmountC();
    await vi.advanceTimersByTimeAsync(999);
    const [, unmountD] = mount(use);
    expect(calls).toHaveLength(1);
    unmountD();
    await vi.advanceTimersByTimeAsync(1001);
    const [[e]] = mount(use);
    expect([calls.length, e()]).toEqual([2, undefined]);
  });

  it('keeps the request when another reader takes over in the same task', async () => {
    const { calls, fetcher } = manual();
    const use = () => createResource(undefined, fetcher, { key: 'k' });
    const [, unmount] = mount(use);
    unmount();
    const [[b], unmountB] = mount(use);
    await flush();
    expect([calls.length, calls[0].signal.aborted]).toEqual([1, false]);
    calls[0].ok('x');
    await flush();
    expect(b()).toBe('x');
    unmountB();
  });

  it('aborts the request when the last reader unmounts', async () => {
    const { calls, fetcher } = manual();
    const [, unmount] = mount(() => createResource(undefined, fetcher, { key: 'k' }));
    unmount();
    await flush();
    expect(calls[0].signal.aborted).toBe(true);
    mount(() => createResource(undefined, fetcher, { key: 'k' }));
    expect(calls).toHaveLength(2);
  });

  it('invalidates by key, by prefix and exactly', async () => {
    const seen: string[] = [];
    const use = (key: unknown[]) =>
      createResource(undefined, async () => String(seen.push(key.join('/'))), { key, staleTime: 1e9 });
    const [[user]] = mount(() => use(['user', 7]));
    mount(() => use(['user', 7, 'posts']));
    mount(() => use(['users']));
    const [, unmountIdle] = mount(() => use(['user', 8]));
    await flush();
    unmountIdle();
    await flush();
    seen.length = 0;
    const done = invalidateResources('user');
    expect([user.loading, user.state]).toEqual([false, 'refreshing']);
    await done;
    expect(seen).toEqual(['user/7', 'user/7/posts']);
    expect(user.state).toBe('ready');
    // The one nobody read is forgotten.
    const [[idle]] = mount(() => use(['user', 8]));
    expect(idle()).toBeUndefined();
    await flush();
    seen.length = 0;
    await invalidateResources(['user', 7], { exact: true });
    expect(seen).toEqual(['user/7']);
    seen.length = 0;
    await invalidateResources();
    expect(seen.sort()).toEqual(['user/7', 'user/7/posts', 'user/8', 'users']);
  });

  it('replaces a request that started before an invalidation', async () => {
    const { calls, fetcher } = manual();
    const [[a]] = mount(() => createResource(undefined, fetcher, { key: 'k' }));
    let settled = false;
    void invalidateResources('k').then(() => (settled = true));
    expect([calls.length, calls[0].signal.aborted, a.loading]).toEqual([2, true, true]);
    calls[0].ok('before');
    await flush();
    expect([a(), a.loading, settled]).toEqual([undefined, true, false]);
    calls[1].ok('after');
    await flush();
    expect([a(), a.loading, settled]).toEqual(['after', false, true]);
  });

  it('ends the wait for a request that is abandoned, whatever the fetcher does', async () => {
    const { calls, fetcher } = manual();
    const [, unmount] = mount(() => createResource(undefined, fetcher, { key: 'k' }));
    const done = invalidateResources('k');
    unmount();
    await done;
    expect(calls[1].signal.aborted).toBe(true);
  });

  it('reports a failure to every reader and tries again for a new one', async () => {
    const { calls, fetcher } = manual();
    const use = () => createResource(undefined, fetcher, { key: 'k' });
    const [[a]] = mount(use);
    const [[b]] = mount(use);
    calls[0].fail(new Error('down'));
    await flush();
    for (const r of [a, b]) expect([r.state, r.loading, (r.error as Error).message]).toEqual(['error', false, 'down']);
    mount(use);
    expect([calls.length, a.loading, a.error]).toEqual([2, true, undefined]);
  });

  it('does not run an effect that reads the data for a quiet refresh with the same result', async () => {
    let runs = 0;
    const [[a]] = mount(() => createResource(undefined, async () => 'same', { key: 'k' }));
    createEffect(() => {
      a();
      runs++;
    });
    await flush();
    const before = runs;
    await invalidateResources('k');
    await flush();
    expect(runs).toBe(before);
  });
});

describe('initialData', () => {
  it('is ready from the first read and requests nothing', async () => {
    const { calls, fetcher } = manual();
    const [id, setId] = createSignal(1);
    const [[user, { refetch }]] = mount(() => createResource(id, fetcher, { initialData: 'server' }));
    expect([user(), user.loading, user.state, user.error]).toEqual(['server', false, 'ready', undefined]);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls).toHaveLength(0);
    refetch();
    await flush();
    expect([calls.length, user(), user.loading]).toEqual([1, 'server', true]);
    // It is the data of the first source value only.
    setId(2);
    await flush();
    expect([calls[1].source, user.loading, user.state]).toEqual([2, true, 'loading']);
  });

  it('accepts null and other empty values', () => {
    const { calls, fetcher } = manual<unknown>();
    for (const initialData of [null, 0, '', false]) {
      const [[r]] = mount(() => createResource(undefined, fetcher, { initialData }));
      expect([r(), r.loading]).toEqual([initialData, false]);
    }
    expect(calls).toHaveLength(0);
  });

  it('refreshes in the background when asked to', async () => {
    const { calls, fetcher } = manual();
    const [[user]] = mount(() =>
      createResource(undefined, fetcher, { initialData: 'server', refreshInitialData: true }),
    );
    expect([calls.length, user(), user.loading, user.state]).toEqual([1, 'server', false, 'refreshing']);
    calls[0].fail(new Error('down'));
    await flush();
    expect([user(), user.state]).toEqual(['server', 'error']);
  });

  it('fills a shared entry for the other readers and does not replace one', async () => {
    const { calls, fetcher } = manual();
    const use = (initialData?: string) => createResource(undefined, fetcher, { key: 'k', initialData });
    const [[a, { mutate }]] = mount(() => use('server'));
    const [[b]] = mount(() => use());
    expect([b(), b.loading, calls.length]).toEqual(['server', false, 0]);
    mutate(() => 'edited');
    const [[c]] = mount(() => use('server'));
    expect([a(), c()]).toEqual(['edited', 'edited']);
  });
});

describe('initialData for an entry that is loading', () => {
  it('ends the loading state; the request goes on', async () => {
    const { calls, fetcher } = manual();
    const [[a]] = mount(() => createResource(undefined, fetcher, { key: 'k' }));
    const [[b]] = mount(() => createResource(undefined, fetcher, { key: 'k', initialData: 'server' }));
    expect([a(), a.loading, b.state, calls.length]).toEqual(['server', false, 'refreshing', 1]);
    calls[0].ok('new');
    await flush();
    expect([a(), b.state]).toEqual(['new', 'ready']);
  });
});

describe('retry', () => {
  beforeEach(() => {
    vi.spyOn(Math, 'random').mockReturnValue(1);
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('is off by default', async () => {
    const { calls, fetcher } = manual();
    const [[r]] = mount(() => createResource(undefined, fetcher, {}));
    calls[0].fail(new Error('down'));
    await vi.advanceTimersByTimeAsync(120_000);
    expect([calls.length, r.state]).toEqual([1, 'error']);
  });

  it('waits longer each time, stays loading, and gives up after the count', async () => {
    const { calls, fetcher } = manual();
    const [[r]] = mount(() => createResource(undefined, fetcher, { retry: 2 }));
    calls[0].fail(new Error('1'));
    await vi.advanceTimersByTimeAsync(999);
    expect([calls.length, r.loading, r.error]).toEqual([1, true, undefined]);
    await vi.advanceTimersByTimeAsync(1);
    expect(calls).toHaveLength(2);
    calls[1].fail(new Error('2'));
    await vi.advanceTimersByTimeAsync(1999);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    calls[2].fail(new Error('3'));
    await flush();
    expect([calls.length, r.loading, r.state, (r.error as Error).message]).toEqual([3, false, 'error', '3']);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(calls).toHaveLength(3);
  });

  it('takes a random part off the wait and stops at 30 seconds', async () => {
    vi.mocked(Math.random).mockReturnValue(0);
    const { calls, fetcher } = manual();
    mount(() => createResource(undefined, fetcher, { retry: 20 }));
    calls[0].fail(new Error('x'));
    await vi.advanceTimersByTimeAsync(500);
    expect(calls).toHaveLength(2);
    for (let i = 1; i < 12; i++) {
      calls[i].fail(new Error('x'));
      await vi.advanceTimersByTimeAsync(15_000);
      expect(calls).toHaveLength(i + 2);
    }
  });

  it('asks a function, which may give the wait', async () => {
    const { calls, fetcher } = manual();
    const seen: unknown[] = [];
    const [[r]] = mount(() =>
      createResource(undefined, fetcher, {
        retry: (e, failures) => {
          seen.push([(e as Error).message, failures]);
          return failures === 1 ? 50 : failures === 2;
        },
      }),
    );
    calls[0].fail(new Error('a'));
    await vi.advanceTimersByTimeAsync(50);
    calls[1].fail(new Error('b'));
    await vi.advanceTimersByTimeAsync(2000);
    calls[2].fail(new Error('c'));
    await flush();
    expect(seen).toEqual([['a', 1], ['b', 2], ['c', 3]]);
    expect(r.state).toBe('error');
  });

  it('honours Retry-After in seconds and as a date', async () => {
    vi.setSystemTime(new Date('2030-01-01T00:00:00Z'));
    const { calls, fetcher } = manual();
    mount(() => createResource(undefined, fetcher, { retry: 5 }));
    calls[0].fail(new Response('', { status: 429, headers: { 'Retry-After': '7' } }));
    await vi.advanceTimersByTimeAsync(6999);
    expect(calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(calls).toHaveLength(2);
    const response = new Response('', { headers: { 'Retry-After': 'Tue, 01 Jan 2030 00:00:27 GMT' } });
    calls[1].fail(Object.assign(new Error('busy'), { response }));
    await vi.advanceTimersByTimeAsync(19_999);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(calls).toHaveLength(3);
  });

  it('does not repeat a request the server refused', async () => {
    const { calls, fetcher } = manual();
    const [[r]] = mount(() => createResource(undefined, fetcher, { retry: 5 }));
    calls[0].fail(new Response('', { status: 404 }));
    await flush();
    expect(r.state).toBe('error');
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls).toHaveLength(1);
  });

  it('stops for an abort, an unmount and a new source', async () => {
    const { calls, fetcher } = manual();
    const [id, setId] = createSignal(1);
    const [[r], unmount] = mount(() => createResource(id, fetcher, { retry: 5 }));
    calls[0].fail(new Error('x'));
    await flush();
    setId(2);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls.map((c) => c.source)).toEqual([1, 2]);
    calls[1].fail(new DOMException('stop', 'AbortError'));
    await vi.advanceTimersByTimeAsync(60_000);
    expect([calls.length, r.loading, r.error]).toEqual([2, false, undefined]);
    setId(3);
    await flush();
    calls[2].fail(new Error('x'));
    await flush();
    unmount();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls).toHaveLength(3);
  });

  it('refetch does not wait for the next try', async () => {
    const { calls, fetcher } = manual();
    const [[r, { refetch }]] = mount(() => createResource(undefined, fetcher, { retry: 5 }));
    calls[0].fail(new Error('x'));
    await flush();
    refetch();
    await flush();
    expect(calls).toHaveLength(2);
    calls[1].ok('x');
    await vi.advanceTimersByTimeAsync(60_000);
    expect([calls.length, r()]).toEqual([2, 'x']);
  });
});

describe('automatic refetch', () => {
  let hidden = false;
  const show = async (visible: boolean) => {
    hidden = !visible;
    document.dispatchEvent(new Event('visibilitychange'));
    if (visible) window.dispatchEvent(new Event('focus'));
    await flush();
  };
  beforeEach(() => {
    hidden = false;
    vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => (hidden ? 'hidden' : 'visible'));
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  /** Counts requests; each takes 100 ms. */
  const counted = () => {
    const c = { n: 0 };
    const fetcher = () => new Promise<number>((ok) => setTimeout(() => ok(++c.n), 100));
    return { c, fetcher };
  };

  it('does nothing unless asked', async () => {
    const { c, fetcher } = counted();
    mount(() => createResource(undefined, fetcher, { key: 'k' }));
    await vi.advanceTimersByTimeAsync(60_000);
    await show(true);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(c.n).toBe(1);
  });

  it('refetches on focus and reconnect once the data is old enough', async () => {
    const { c, fetcher } = counted();
    const [[r], unmount] = mount(() =>
      createResource(undefined, fetcher, { refetchOnFocus: true, refetchOnReconnect: true, staleTime: 2000 }),
    );
    await vi.advanceTimersByTimeAsync(1000);
    await show(true);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(1000);
    expect(c.n).toBe(1);
    await vi.advanceTimersByTimeAsync(1000);
    await show(false);
    expect(r.state).toBe('ready');
    await show(true);
    expect([r.state, r.loading]).toEqual(['refreshing', false]);
    await vi.advanceTimersByTimeAsync(100);
    expect(r()).toBe(2);
    await vi.advanceTimersByTimeAsync(2000);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(100);
    expect(r()).toBe(3);
    unmount();
    await vi.advanceTimersByTimeAsync(60_000);
    await show(true);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(1000);
    expect(c.n).toBe(3);
  });

  it('polls, pauses in a hidden tab and catches up when it is shown', async () => {
    const { c, fetcher } = counted();
    const [, unmount] = mount(() => createResource(undefined, fetcher, { refetchInterval: 1000 }));
    await vi.advanceTimersByTimeAsync(100 + 1100 * 3);
    expect(c.n).toBe(4);
    await show(false);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(c.n).toBe(4);
    await show(true);
    await vi.advanceTimersByTimeAsync(100);
    expect(c.n).toBe(5);
    await vi.advanceTimersByTimeAsync(1100);
    expect(c.n).toBe(6);
    unmount();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(c.n).toBe(6);
  });

  it('goes on polling after a failure', async () => {
    let n = 0;
    const [[r]] = mount(() =>
      createResource(undefined, async () => (++n === 2 ? Promise.reject(new Error('x')) : n), { refetchInterval: 1000 }),
    );
    await vi.advanceTimersByTimeAsync(1000);
    expect([r(), r.state]).toEqual([1, 'error']);
    await vi.advanceTimersByTimeAsync(1000);
    expect([r(), r.state]).toEqual([3, 'ready']);
  });

  it('shares the polling of resources with the same key', async () => {
    const { c, fetcher } = counted();
    const use = () => createResource(undefined, fetcher, { key: 'k', refetchInterval: 1000 });
    mount(use);
    await vi.advanceTimersByTimeAsync(500);
    mount(use);
    await vi.advanceTimersByTimeAsync(600 + 1100 * 2);
    expect(c.n).toBe(3);
  });
});

describe('optimistic', () => {
  /** A list on a server that the test drives by hand. */
  const list = async () => {
    const { calls, fetcher } = manual<string[]>();
    const [[r, actions], unmount] = mount(() => createResource(undefined, fetcher, { key: 'list' }));
    const loaded = ['a'];
    calls[0].ok(loaded);
    await flush();
    const add = (name: string, refetch?: boolean) => {
      const request = manual<string>();
      const done = actions.optimistic(
        (l) => [...(l ?? []), name],
        () => request.fetcher(name, { signal: new AbortController().signal }),
        { refetch },
      );
      done.catch(() => {});
      return { ok: () => request.calls[0].ok(name), fail: () => request.calls[0].fail(new Error(name)), done };
    };
    return { r, actions, calls, add, loaded, unmount };
  };

  it('shows the change at once, keeps it, and asks for the data afterwards', async () => {
    const { r, calls, add } = await list();
    const b = add('b');
    expect([r(), r.loading, calls.length]).toEqual([['a', 'b'], false, 1]);
    b.ok();
    expect(await b.done).toBe('b');
    expect([r(), r.loading, r.state, calls.length]).toEqual([['a', 'b'], false, 'refreshing', 2]);
    calls[1].ok(['a', 'B']);
    await flush();
    expect(r()).toEqual(['a', 'B']);
  });

  it('restores the very same data on failure and rejects', async () => {
    const { r, calls, add, loaded } = await list();
    const b = add('b');
    b.fail();
    await expect(b.done).rejects.toThrow('b');
    expect(r()).toBe(loaded);
    expect([r.error, calls.length]).toEqual([undefined, 2]);
  });

  it('takes back only the failed one of overlapping changes, in any order', async () => {
    for (const [first, second, left] of [
      ['fail b', 'ok c', ['a', 'c']],
      ['ok c', 'fail b', ['a', 'c']],
      ['ok b', 'fail c', ['a', 'b']],
      ['fail c', 'ok b', ['a', 'b']],
      ['fail c', 'fail b', ['a']],
      ['ok c', 'ok b', ['a', 'b', 'c']],
    ] as const) {
      const { r, calls, add, unmount } = await list();
      const m: Record<string, ReturnType<typeof add>> = { b: add('b'), c: add('c') };
      expect(r()).toEqual(['a', 'b', 'c']);
      for (const step of [first, second]) {
        expect(calls).toHaveLength(1);
        const [how, name] = step.split(' ');
        m[name][how as 'ok' | 'fail']();
        await flush();
      }
      expect([first, second, r()]).toEqual([first, second, left]);
      // One request, after the last of them.
      expect(calls).toHaveLength(2);
      unmount();
      await flush();
      await invalidateResources();
    }
  });

  it('does not lose or repeat a change to data that arrives meanwhile', async () => {
    const { r, calls, add, actions } = await list();
    actions.refetch();
    await flush();
    const b = add('b');
    // The server may or may not have had b when it answered.
    calls[1].ok(['a', 'b']);
    await flush();
    expect([r(), r.loading]).toEqual([['a', 'b'], false]);
    b.ok();
    await flush();
    expect([r(), calls.length]).toEqual([['a', 'b'], 3]);
    calls[2].ok(['a', 'b', 'x']);
    await flush();
    expect(r()).toEqual(['a', 'b', 'x']);
  });

  it('replaces a request from before the change was made', async () => {
    const { r, calls, add, actions } = await list();
    actions.refetch();
    await flush();
    const b = add('b', false);
    b.ok();
    await flush();
    expect([calls.length, calls[1].signal.aborted]).toEqual([3, true]);
    expect(r()).toEqual(['a', 'b']);
  });

  it('can leave the data alone afterwards', async () => {
    const { r, calls, add, actions } = await list();
    const b = add('b', false);
    actions.mutate((l) => [...l!, 'm']);
    expect(r()).toEqual(['a', 'b', 'm']);
    b.fail();
    await flush();
    expect([r(), calls.length]).toEqual([['a', 'm'], 1]);
  });

  it('works before the first data is there', async () => {
    const { calls, fetcher } = manual<string[]>();
    const [[r, { optimistic }]] = mount(() => createResource(undefined, fetcher, {}));
    let ok!: () => void;
    void optimistic((l) => [...(l ?? []), 'b'], () => new Promise<void>((done) => (ok = done)));
    expect(r()).toEqual(['b']);
    ok();
    await flush();
    calls[1].ok(['a', 'b']);
    await flush();
    expect(r()).toEqual(['a', 'b']);
  });

  it('refreshes for the next reader when nobody is left', async () => {
    const { calls, add, unmount } = await list();
    const b = add('b');
    unmount();
    b.ok();
    await flush();
    expect(calls).toHaveLength(1);
    const { fetcher, calls: later } = manual<string[]>();
    const [[r]] = mount(() => createResource(undefined, fetcher, { key: 'list' }));
    expect([r(), r.state, later.length]).toEqual([['a', 'b'], 'refreshing', 1]);
  });

  it('takes the change back when the request throws at once', async () => {
    const { r, actions, loaded } = await list();
    await expect(
      actions.optimistic(
        (l) => [...l!, 'b'],
        () => {
          throw new Error('sync');
        },
      ),
    ).rejects.toThrow('sync');
    expect(r()).toBe(loaded);
  });
});

describe('Suspense', () => {
  it('suspends the boundary only while there is nothing to show', async () => {
    const suspended: unknown[] = [];
    const g = globalThis as { __krateSuspenseHook?: unknown };
    g.__krateSuspenseHook = { current: () => 'boundary', suspend: (b: unknown, p: unknown) => suspended.push([b, p]) };
    try {
      const { calls, fetcher } = manual();
      const [[a]] = mount(() => createResource(undefined, fetcher, { key: 'k' }));
      a();
      expect(suspended).toHaveLength(1);
      expect((suspended[0] as unknown[])[0]).toBe('boundary');
      calls[0].ok('x');
      await (suspended[0] as unknown[])[1];
      expect(a()).toBe('x');
      void invalidateResources('k');
      a();
      expect(suspended).toHaveLength(1);
    } finally {
      delete g.__krateSuspenseHook;
    }
  });
});
