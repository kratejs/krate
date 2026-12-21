import { describe, it, expect, beforeEach } from 'vitest';
import {
  createSignal,
  createEffect,
  krateBranchEffect,
  krateDerived,
  krateRenderDeps,
  createMemo,
  onCleanup,
  disposeAll,
  onMount,
  krateEnterScope,
  krateLeaveScope,
  krateDisposeExcept,
} from './signal';

const flush = () => new Promise((r) => setTimeout(r, 0));

describe('createSignal', () => {
  beforeEach(() => disposeAll());

  it('reads and writes values', () => {
    const [n, setN] = createSignal(1);
    expect(n()).toBe(1);
    setN(2);
    expect(n()).toBe(2);
    setN((p) => p + 3);
    expect(n()).toBe(5);
  });

  it('does not notify when the value is unchanged', async () => {
    const [n, setN] = createSignal(1);
    let runs = 0;
    createEffect(() => {
      n();
      runs++;
    });
    await flush();
    const before = runs;
    setN(1);
    await flush();
    expect(runs).toBe(before);
  });

  it('runs dependent effects with the new value', async () => {
    const [n, setN] = createSignal(0);
    let seen = -1;
    createEffect(() => {
      seen = n();
    });
    setN(7);
    await flush();
    expect(seen).toBe(7);
  });
});

describe('createMemo', () => {
  beforeEach(() => disposeAll());

  it('caches until a dependency changes', async () => {
    const [n, setN] = createSignal(2);
    let computations = 0;
    const doubled = createMemo(() => {
      computations++;
      return n() * 2;
    });
    await flush();
    expect(doubled()).toBe(4);
    expect(doubled()).toBe(4);
    expect(computations).toBe(1);
    setN(5);
    await flush();
    expect(doubled()).toBe(10);
  });
});

describe('onCleanup / disposeAll', () => {
  it('runs cleanups when the world is disposed', async () => {
    let cleaned = false;
    createEffect(() => {
      onCleanup(() => {
        cleaned = true;
      });
    });
    await flush();
    disposeAll();
    expect(cleaned).toBe(true);
  });
});

describe('route scopes and onMount', () => {
  it("keeps the cleanups a kept layout's onMount registers across a soft navigation", async () => {
    const log: string[] = [];
    krateEnterScope('_lkeep_');
    onMount(() => onCleanup(() => log.push('layout')));
    krateLeaveScope();
    onMount(() => onCleanup(() => log.push('page')));
    await Promise.resolve();
    krateDisposeExcept(['_lkeep_']);
    expect(log).toEqual(['page']);
    disposeAll();
    expect(log).toEqual(['page', 'layout']);
  });
});

describe('compiled render dependencies', () => {
  beforeEach(() => disposeAll());

  it('subscribes a derived reader after setup without re-running its initializer', () => {
    let runs = 0;
    const deps = krateRenderDeps(() => [late()]);
    const value = krateDerived(() => ++runs, deps);
    expect(value()).toBe(1);
    const [late, setLate] = createSignal(0);
    deps.ready();
    deps.ready();
    expect(value()).toBe(1);
    setLate(1);
    expect(value()).toBe(2);
  });

  it('does not subscribe a reader disposed before the final hook', () => {
    let reads = 0;
    const deps = krateRenderDeps(() => [++reads]);
    const stop = createEffect(() => { deps(); });
    stop();
    deps.ready();
    expect(reads).toBe(0);
    expect(deps()).toEqual([1]);
  });

  it('reconciles an outer guard before a child even after re-subscribing', async () => {
    const [item, setItem] = createSignal<{ id: string } | null>({ id: 'first' });
    const [refresh, setRefresh] = createSignal(0);
    const seen: string[] = [];
    krateBranchEffect(() => {
      refresh();
      if (!item()) stop();
    });
    const stop = krateBranchEffect(() => { seen.push(item()!.id); });
    setRefresh(1);
    await flush();
    setItem(null);
    await flush();
    expect(seen).toEqual(['first']);
  });

  it('keeps ordinary observers in queue order when branches also run', async () => {
    const [a, setA] = createSignal(0);
    const [b, setB] = createSignal(0);
    const order: string[] = [];
    createEffect(() => { a(); order.push('a'); });
    krateBranchEffect(() => { a(); order.push('branch'); });
    createEffect(() => { b(); order.push('b'); });
    order.length = 0;
    setB(1);
    setA(1);
    await flush();
    expect(order).toEqual(['branch', 'b', 'a']);
  });
});
