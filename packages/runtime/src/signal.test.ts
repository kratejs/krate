import { describe, it, expect, beforeEach } from 'vitest';
import {
  createSignal,
  createEffect,
  krateDerived,
  krateRenderDeps,
  createMemo,
  onCleanup,
  disposeAll,
  onMount,
  krateEnterScope,
  krateLeaveScope,
  krateDisposeExcept,
  krateFlushSync,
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
});

describe('dynamic source transitions (single <-> multi)', () => {
  beforeEach(() => disposeAll());

  it('unsubscribes cleanly after shrinking from 2 sources to 1 and disposing', async () => {
    const [mode, setMode] = createSignal(true);
    const [extra, setExtra] = createSignal(1);
    let runs = 0;
    const stop = createEffect(() => {
      runs++;
      if (mode()) extra();
    });
    expect(runs).toBe(1);

    // Shrink from 2 sources (mode, extra) down to 1 source (mode)
    setMode(false);
    await flush();
    expect(runs).toBe(2);

    // extra is no longer tracked
    setExtra(2);
    await flush();
    expect(runs).toBe(2);

    // Disposing must unsubscribe the remaining single source (mode)
    stop();
    setMode(true);
    await flush();
    expect(runs).toBe(2);
  });

  it('keeps tracking and settling after shrinking to 1 memo source and growing again', async () => {
    const [flag, setFlag] = createSignal(true);
    const [n, setN] = createSignal(1);
    const [other, setOther] = createSignal(10);
    const doubled = createMemo(() => n() * 2);
    const derived = krateDerived(() => (flag() ? doubled() + other() : doubled()));

    expect(derived()).toBe(12);

    // Shrink derived from 3 sources to 2, then test settling when reading only doubled
    setFlag(false);
    await flush();
    expect(derived()).toBe(2);

    setN(5);
    await flush();
    expect(derived()).toBe(10);

    // Grow back to multi-source
    setFlag(true);
    await flush();
    expect(derived()).toBe(20);
    setOther(30);
    await flush();
    expect(derived()).toBe(40);
  });

  it('aborts cleanly if a createMemo writes a signal it reads', () => {
    const [n, setN] = createSignal(0);
    const loop = createMemo(() => {
      const v = n();
      if (v > 0) setN(v + 1);
      return v;
    });
    expect(loop()).toBe(0);
    setN(1);
    expect(() => {
      // Force synchronous flush to hit MAX_UPDATE_PASSES cleanly
      krateFlushSync();
    }).toThrow(/Maximum update depth exceeded/);
  });
});
