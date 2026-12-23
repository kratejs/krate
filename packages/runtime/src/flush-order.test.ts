import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  createEffect,
  createMemo,
  createRoot,
  createSignal,
  disposeAll,
  krateDerived,
  krateFlushSync,
  krateHosted,
  onCleanup,
  onMount,
  untrack,
} from './signal.js';
import { krateList } from './list.js';
import { h } from './dom.js';
import { krateWithOwner } from './effects.js';

type Row = { id: string; g: string };
const ALL: Row[] = [{ id: 'a', g: 'x' }, { id: 'b', g: 'x' }, { id: 'c', g: 'y' }, { id: 'd', g: 'z' }];

let errors: unknown[];
beforeEach(() => {
  disposeAll();
  errors = [];
  vi.spyOn(console, 'error').mockImplementation((...args) => void errors.push(args));
});
afterEach(() => {
  vi.restoreAllMocks();
  if (errors.length) throw new Error('logged: ' + errors.join('\n'));
});

const el = (tag: any, props: any, ...children: unknown[]) => h(tag, props, ...children);

/** A list whose rows read the row before them, as text, attribute and condition. */
function neighbours(rows: () => Row[], runs?: string[]) {
  const ul = document.createElement('ul');
  const render = (item: any, index: any) =>
    el(
      'li',
      { title: () => (index() > 0 ? rows()[index() - 1].id : 'first') },
      () => (index() === 0 || rows()[index() - 1].g !== item().g ? el('b', null, () => item().g) : null),
      () => {
        runs?.push(item().id);
        return item().id + (index() > 0 ? rows()[index() - 1].id : '-');
      },
    );
  ul.appendChild(krateList(rows, (r: any) => r.id, render as any, 1).mount());
  return { ul, look: () => Array.from(ul.children, (li) => li.textContent + '/' + (li as HTMLElement).title).join(' ') };
}

describe('what a list drops', () => {
  const START = 'xa-/first ba/a ycb/b zdc/c';

  it.each(['signal', 'memo'])('does not run again when a %s of rows shrinks, clears, grows and reorders', (kind) => {
    const [source, setRows] = createSignal(ALL);
    const rows = kind === 'memo' ? createMemo(() => [...source()]) : source;
    const { look } = neighbours(rows);
    const show = (next: Row[]) => {
      setRows(next);
      krateFlushSync();
      return look();
    };
    for (let i = 0; i < 2; i++) {
      expect(look()).toBe(START);
      expect(show([ALL[2]])).toBe('yc-/first');
      expect(show(ALL)).toBe(START);
      expect(show([])).toBe('');
      expect(show(ALL)).toBe(START);
      expect(show([ALL[3], ALL[0]])).toBe('zd-/first xad/d');
      expect(show(ALL)).toBe(START);
    }
  });

  it('does not run again when the rows are a memo and the row reads what the memo reads', () => {
    const [q, setQ] = createSignal('');
    const rows = createMemo(() => ALL.filter((r) => !q() || r.id === q()));
    const picked = createMemo(() => rows().length);
    const ul = document.createElement('ul');
    const seen: string[] = [];
    const render = (item: any, index: any) =>
      el('li', null, () => {
        const text = q() + item().id + (index() > 0 ? rows()[index() - 1].id : '-') + picked();
        seen.push(text);
        return text;
      });
    ul.appendChild(krateList(rows, (r: any) => r.id, render as any, 1).mount());
    for (let i = 0; i < 2; i++) {
      seen.length = 0;
      setQ('c');
      krateFlushSync();
      expect(seen).toEqual(['cc-1']);
      seen.length = 0;
      setQ('');
      krateFlushSync();
      expect([...seen].sort()).toEqual(['a-4', 'ba4', 'cb4', 'dc4']);
      expect(ul.textContent).toBe('a-4ba4cb4dc4');
    }
  });

  it('does not run again when the list ran for another signal before', () => {
    const [rows, setRows] = createSignal(ALL);
    const [filter, setFilter] = createSignal('');
    const { look } = neighbours(() => rows().filter((r) => r.id !== filter()));
    const ul = document.createElement('ul');
    ul.appendChild(krateList(() => (filter(), rows()), (r: any) => r.id, ((item: any, i: any) =>
      el('li', null, () => item().id + (i() ? rows()[i() - 1].id : '-'))) as any, 1).mount());
    // The list subscribes to the rows again, now behind its own rows.
    setFilter('none');
    krateFlushSync();
    setRows([ALL[2]]);
    krateFlushSync();
    expect(ul.textContent).toBe('c-');
    expect(look()).toBe('yc-/first');
  });

  it('runs each effect of a row that stays once, after the list', () => {
    const [rows, setRows] = createSignal(ALL);
    const runs: string[] = [];
    neighbours(rows, runs);
    for (const next of [[ALL[3], ALL[1], ALL[0]], [...ALL], [ALL[1], ALL[2]], [...ALL].reverse()]) {
      const kept = rows().filter((r) => next.includes(r));
      runs.length = 0;
      setRows(next);
      krateFlushSync();
      expect([...runs].sort()).toEqual(next.map((r) => r.id).sort());
      expect(kept.length).toBeGreaterThan(0);
    }
  });

  it('holds for lists in lists, and for a memo of the row that its effect reads', () => {
    const make = (n: number) => Array.from({ length: n }, (_, g) => ({ id: 'g' + g, items: Array.from({ length: n }, (_, i) => ({ id: g + '.' + i })) }));
    const [groups, setGroups] = createSignal(make(3));
    const root = document.createElement('div');
    const calls = vi.fn();
    const outer = krateList(groups, (g: any) => g.id, ((group: any, gi: any) =>
      el('section', null, krateList(() => groups()[gi()].items, (i: any) => i.id, ((item: any, i: any) => {
        const before = createMemo(() => {
          calls(group().id + item().id);
          return i() > 0 ? groups()[gi()].items[i() - 1].id : '-';
        });
        return el('i', null, () => before() + '<' + item().id + ' ');
      }) as any, 1))) as any, 1);
    root.appendChild(outer.mount());
    const expected = (n: number) => make(n).map((g) => g.items.map((it, i) => (i ? g.items[i - 1].id : '-') + '<' + it.id + ' ').join('')).join('');
    for (const n of [1, 3, 2, 3, 0, 3]) {
      calls.mockClear();
      setGroups(make(n));
      krateFlushSync();
      expect(root.textContent).toBe(expected(n));
      const ran = calls.mock.calls.map((c) => c[0]);
      expect(new Set(ran).size).toBe(ran.length);
    }
  });
});

describe('what a condition drops', () => {
  it('does not read a value that goes in the same change', () => {
    const [obj, setObj] = createSignal<{ a: { b: string } } | null>({ a: { b: '1' } });
    const [on, setOn] = createSignal(true);
    const Child = (props: any) => el('i', { title: () => props.v }, () => props.v);
    const box = el('div', null, () =>
      on() ? el(Child, { get v() { return obj()!.a.b; } }) : null) as HTMLElement;
    for (let i = 0; i < 3; i++) {
      // The reader is dropped whichever of the two is written first.
      if (i % 2) setOn(false);
      setObj(null);
      setOn(false);
      krateFlushSync();
      expect(box.textContent).toBe('');
      setObj({ a: { b: String(i) } });
      setOn(true);
      krateFlushSync();
      expect(box.textContent).toBe(String(i));
    }
  });

  it('settles memos of memos before it decides', () => {
    const [n, setN] = createSignal(2);
    const items = createMemo(() => Array.from({ length: n() }, (_, i) => ({ id: i })));
    const last = createMemo(() => items().length - 1);
    const open = createMemo(() => last() >= 1);
    const seen: number[] = [];
    createEffect(() => {
      if (!open()) return;
      createEffect(() => void (n(), seen.push(items()[1].id)));
    });
    setN(3);
    krateFlushSync();
    setN(0);
    krateFlushSync();
    setN(4);
    krateFlushSync();
    expect(seen).toEqual([1, 1, 1]);
  });

  it('settles a derived value that decides, and one the dropped effect reads', () => {
    const [user, setUser] = createSignal<{ name: string } | null>({ name: 'a' });
    const signedIn = krateDerived(() => !!user());
    const seen: string[] = [];
    createEffect(() => {
      if (!signedIn()) return;
      const name = krateDerived(() => user()!.name);
      createEffect(() => void seen.push(name()));
    });
    for (const next of [{ name: 'b' }, null, { name: 'c' }, null]) {
      setUser(next);
      krateFlushSync();
    }
    // A derived value has no equality check, so the condition ran for 'b' too.
    expect(seen).toEqual(['a', 'b', 'c']);
  });

  it('counts for what it creates untracked, under a component, or in a mount callback', async () => {
    const [value, setValue] = createSignal<{ n: number } | null>({ n: 1 });
    const [tick, setTick] = createSignal(0);
    const seen: string[] = [];
    let stops: Array<() => void> = [];
    createEffect(() => {
      tick();
      for (const stop of stops) stop();
      stops = [];
      if (!value()) return;
      untrack(() => {
        stops.push(createEffect(() => void seen.push('untracked' + value()!.n)));
        krateWithOwner(() => stops.push(createEffect(() => void seen.push('owned' + value()!.n))));
        onMount(() => stops.push(createEffect(() => void seen.push('mounted' + value()!.n))));
      });
    });
    await Promise.resolve();
    setTick(1);
    krateFlushSync();
    await Promise.resolve();
    seen.length = 0;
    setValue(null);
    krateFlushSync();
    expect(seen).toEqual([]);
  });

  it('counts for what it creates in a later task', async () => {
    const [value, setValue] = createSignal<{ n: number } | null>({ n: 1 });
    const seen: number[] = [];
    let stop = () => {};
    let later = () => {};
    createEffect(() => {
      stop();
      if (!value()) return;
      later = untrack(() => krateHosted(() => void (stop = createEffect(() => void seen.push(value()!.n)))));
    });
    later();
    setValue({ n: 2 });
    krateFlushSync();
    later();
    setValue(null);
    krateFlushSync();
    expect(seen).toEqual([1, 2]);
  });
});

describe('the order of a flush', () => {
  it('keeps queue order for effects that do not contain each other', () => {
    const [a, setA] = createSignal(0);
    const [b, setB] = createSignal(0);
    const order: string[] = [];
    createEffect(() => void (a(), order.push('a')));
    createEffect(() => void (b(), order.push('b')));
    order.length = 0;
    setB(1);
    setA(1);
    krateFlushSync();
    expect(order).toEqual(['b', 'a']);
  });

  it('sees one state in a batch of writes, and runs an effect of several memos once', () => {
    const [a, setA] = createSignal(1);
    const sum = createMemo(() => a() + 1);
    const twice = createMemo(() => sum() * 2);
    const seen: string[] = [];
    createEffect(() => void seen.push([a(), sum(), twice()].join(',')));
    // Reading before the flush settles the memos without the effect.
    setA(2);
    expect(twice()).toBe(6);
    setA(3);
    krateFlushSync();
    setA(4);
    krateFlushSync();
    expect(seen).toEqual(['1,2,4', '3,4,8', '4,5,10']);
  });

  it('runs an effect of a derived value of a memo once', () => {
    const [a, setA] = createSignal(1);
    const [b, setB] = createSignal(0);
    const seen: string[] = [];
    const sum = createMemo(() => a() + 1);
    const twice = krateDerived(() => sum() * 2);
    createEffect(() => void seen.push(b() + ',' + twice()));
    seen.length = 0;
    for (const n of [2, 3]) {
      // Written first, so the effect is ahead of the memo in the queue.
      setB(n);
      setA(n);
      krateFlushSync();
    }
    expect(seen).toEqual(['2,6', '3,8']);
  });

  it('does not run an effect whose memo gives the same value', () => {
    const [n, setN] = createSignal(1);
    const odd = createMemo(() => n() % 2);
    const label = createMemo(() => (odd() ? 'odd' : 'even'));
    const run = vi.fn();
    createEffect(() => void run(label()));
    setN(3);
    krateFlushSync();
    expect(run.mock.calls).toEqual([['odd']]);
    setN(4);
    krateFlushSync();
    expect(run.mock.calls).toEqual([['odd'], ['even']]);
  });

  it('holds for a change made inside an effect', () => {
    const [go, setGo] = createSignal(0);
    const [rows, setRows] = createSignal(ALL);
    const [tick, setTick] = createSignal(0);
    createEffect(() => {
      if (go()) setRows(go() % 2 ? [ALL[3]] : ALL);
    });
    const ul = document.createElement('ul');
    const seen: string[] = [];
    ul.appendChild(krateList(rows, (r: any) => r.id, ((item: any, i: any) =>
      el('li', null, () => {
        seen.push(item().id);
        return tick() + item().id + (i() ? rows()[i() - 1].id : '-');
      })) as any, 1).mount());
    for (let n = 1; n < 5; n++) {
      seen.length = 0;
      setGo(n);
      // Queues the rows' effects in the pass whose first effect drops them.
      setTick(n);
      krateFlushSync();
      expect(ul.children).toHaveLength(n % 2 ? 1 : 4);
      expect(new Set(seen).size).toBe(seen.length);
    }
  });

  it('lets an effect that writes what it reads run once more, unless its owner drops it', () => {
    const [n, setN] = createSignal(0);
    const seen: number[] = [];
    createEffect(() => {
      if (n() > 1) return;
      createEffect(() => {
        seen.push(n());
        if (n() === 1) setN(2);
      });
    });
    setN(1);
    krateFlushSync();
    expect(seen).toEqual([0, 1]);

    const [m, setM] = createSignal(0);
    const runs: number[] = [];
    createEffect(() => {
      runs.push(m());
      if (m() === 1) setM(2);
    });
    setM(1);
    krateFlushSync();
    expect(runs).toEqual([0, 1, 2]);
  });

  it('runs what stays, and reports the error, when an owner throws', () => {
    const [n, setN] = createSignal(0);
    const seen: number[] = [];
    let stop = () => {};
    createEffect(() => {
      if (n() === 1) throw new Error('outer');
      untrack(() => createRoot((dispose) => {
        stop();
        stop = dispose;
        createEffect(() => void seen.push(n()));
      }));
    });
    setN(1);
    expect(() => krateFlushSync()).toThrow('outer');
    expect(seen).toEqual([0, 1]);
  });

  it('runs a cleanup of a dropped effect once, before the owner renders again', () => {
    const [n, setN] = createSignal(0);
    const log: string[] = [];
    createEffect(() => {
      const at = n();
      log.push('outer' + at);
      createEffect(() => {
        log.push('inner' + n());
        onCleanup(() => log.push('gone' + at));
      });
    });
    setN(1);
    krateFlushSync();
    expect(log).toEqual(['outer0', 'inner0', 'gone0', 'outer1', 'inner1']);
  });

  it('gives a memo that returns a function that function', () => {
    const [n, setN] = createSignal(1);
    const get = createMemo(() => { const at = n(); return () => at; });
    expect(get()()).toBe(1);
    setN(2);
    expect(get()()).toBe(2);
  });

  it('lets a memo that failed recover', () => {
    const [v, setV] = createSignal<{ n: number } | null>({ n: 1 });
    const n = createMemo(() => v()!.n);
    const seen: number[] = [];
    createEffect(() => { if (v()) seen.push(n()); });
    setV(null);
    expect(() => krateFlushSync()).toThrow();
    setV({ n: 3 });
    krateFlushSync();
    expect(seen).toEqual([1, 3]);
  });
});
