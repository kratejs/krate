import { describe, expect, it, vi } from 'vitest';
import { krateBindList, krateList } from './list.js';
import { h, krateSetExitHook } from './dom.js';
import { createSignal, krateFlushSync, onCleanup } from './signal.js';
import { krateCondSwap } from './slots.js';
import { krateWithOwner } from './effects.js';

describe('krateList', () => {
  it('carries its arguments for custom renderers', () => {
    const [items] = createSignal([1, 2]);
    const key = (i: unknown) => i;
    const render = (i: unknown) => h('li', null, String(i));
    const list = krateList(items, key, render, 1);
    expect(list.__ka).toBe(1);
    expect(list.items).toBe(items);
    expect(list.items()).toEqual([1, 2]);
    expect(list.key).toBe(key);
    expect(list.render).toBe(render);
    expect(list.mode).toBe(1);
  });

  it('still mounts as DOM', () => {
    const [items, setItems] = createSignal(['a', 'b']);
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items, (i) => i, (i) => h('li', null, String(i)), 0).mount());
    expect(ul.querySelectorAll('li')).toHaveLength(2);
    setItems(['a', 'b', 'c']);
    krateFlushSync();
    expect(ul.textContent).toBe('abc');
  });
});

describe('krateList object keys', () => {
  const mountList = (items: () => unknown[], key: (i: any) => unknown) => {
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items as any, key, (i: any) => h('li', null, String(i.n ?? i)), 0).mount());
    return ul;
  };

  it('keys distinct DOM nodes apart without a duplicate-key warning', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const a = document.createElement('span');
    const b = document.createElement('span');
    const [items] = createSignal<unknown[]>([{ n: 'a', k: a }, { n: 'b', k: b }]);
    const ul = mountList(items, (i) => i.k);
    expect(ul.querySelectorAll('li')).toHaveLength(2);
    const msgs = spy.mock.calls.map((c) => String(c[0]));
    expect(msgs.some((m) => m.includes('same key'))).toBe(false);
    expect(msgs.filter((m) => m.includes('use a string or number') || m.includes('Use a string or number'))).toHaveLength(msgs.length);
    spy.mockRestore();
  });

  it('keeps the row of an object key across updates', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const a = { id: 1 };
    const b = { id: 2 };
    const ia = { n: 'a', k: a };
    const ib = { n: 'b', k: b };
    const [items, setItems] = createSignal<unknown[]>([ia, ib]);
    const ul = mountList(items, (i) => i.k);
    const rowB = ul.querySelectorAll('li')[1];
    setItems([ib, ia]);
    krateFlushSync();
    const lis = ul.querySelectorAll('li');
    expect(lis[0]).toBe(rowB);
    expect(ul.textContent).toBe('ba');
    spy.mockRestore();
  });

  it('leaves primitive keys as they were', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const [items, setItems] = createSignal<unknown[]>(['x', 'y']);
    const ul = mountList(items, (i) => i);
    const rowY = ul.querySelectorAll('li')[1];
    setItems(['y', 'x']);
    krateFlushSync();
    expect(ul.querySelectorAll('li')[0]).toBe(rowY);
    setItems(['y', 'y']);
    krateFlushSync();
    expect(spy.mock.calls.some((c) => String(c[0]).includes('same key'))).toBe(true);
    spy.mockRestore();
  });
});

describe('keyed row updates', () => {
  it('keeps duplicate keys separate from explicit keys containing the old suffix', () => {
    const warn = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      const values = ['x', 'x', 'x\u00001'];
      const [items, setItems] = createSignal(values);
      const ul = document.createElement('ul');
      ul.appendChild(krateList(items, (i) => i, (get: any) => h('li', null, () => get()), 1).mount());
      const nodes = Array.from(ul.children);
      setItems(values.slice());
      krateFlushSync();
      expect(Array.from(ul.children, (n) => n.textContent)).toEqual(values);
      expect(ul.children[1]).toBe(nodes[1]);
      expect(ul.children[2]).toBe(nodes[2]);
      expect(warn).toHaveBeenCalledTimes(2);
    } finally {
      warn.mockRestore();
    }
  });

  it('updates a stable key in place and evaluates keys once even on a late mismatch', () => {
    const [items, setItems] = createSignal([{ id: 1, text: 'a' }, { id: 2, text: 'b' }]);
    const key = vi.fn((item: any) => item.id);
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items, key, (get: any) => h('li', null, () => get().text), 1).mount());
    const first = ul.firstElementChild;
    setItems([{ id: 1, text: 'A' }, { id: 2, text: 'B' }]);
    krateFlushSync();
    expect(ul.textContent).toBe('AB');
    setItems([{ id: 1, text: 'C' }, { id: 3, text: 'D' }]);
    krateFlushSync();
    expect(ul.textContent).toBe('CD');
    expect(ul.firstElementChild).toBe(first);
    expect(key).toHaveBeenCalledTimes(6);
  });
});

describe('rows without markers (k:ID;1)', () => {
  it('adopts one element per item with the items keys and reorders them', () => {
    const ul = document.createElement('ul');
    ul.innerHTML = '<!--k:3;1--><li>a</li><li>b</li><li>a</li><!--/k:3;1-->';
    const [a, b, a2] = Array.from(ul.children);
    const [items, setItems] = createSignal(['a', 'b', 'a']);
    krateBindList(ul.firstChild as Comment, items, (i) => i, (item) => h('li', null, String(item)), 0);
    expect(Array.from(ul.children)).toEqual([a, b, a2]);
    setItems(['b', 'a', 'a', 'c']);
    krateFlushSync();
    expect(ul.textContent).toBe('baac');
    expect(ul.children[0]).toBe(b);
    expect(ul.children[1]).toBe(a);
  });

  it('renders again when the rows do not match the items', () => {
    const ul = document.createElement('ul');
    ul.innerHTML = '<!--k:4;1--><li>x</li><!--/k:4;1-->';
    const [items] = createSignal(['a', 'b']);
    krateBindList(ul.firstChild as Comment, items, (i) => i, (item) => h('li', null, String(item)), 0);
    expect(ul.textContent).toBe('ab');
  });
});

describe('keyed hydration and order changes', () => {
  it('adopts an unknown server key by position without stealing an explicit match', () => {
    const ul = document.createElement('ul');
    ul.innerHTML = '<!--k:7--><!--k:7:$x--><li>a</li><!--/k:7:$x--><!--k:7:$b--><li>b</li><!--/k:7:$b--><!--/k:7-->';
    const [a, b] = Array.from(ul.children);
    const [items, setItems] = createSignal(['a', 'b']);
    krateBindList(ul.firstChild as Comment, items, (i) => i, (item) => h('li', null, String(item)), 0);
    expect(ul.children[0]).toBe(a);
    expect(ul.children[1]).toBe(b);
    setItems(['b', 'a']);
    krateFlushSync();
    expect(ul.children[0]).toBe(b);
    expect(ul.children[1]).toBe(a);
  });

  it('renders new values for stable keys in value mode and refreshes indices after moves', () => {
    const [items, setItems] = createSignal([{ id: 1, text: 'a' }, { id: 2, text: 'b' }]);
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items, (r: any) => r.id, (r: any, i) => h('li', null, String(i) + r.text), 0).mount());
    const second = ul.lastElementChild;
    setItems([{ id: 1, text: 'A' }, items()[1]]);
    krateFlushSync();
    expect(ul.textContent).toBe('0A1b');
    expect(ul.lastElementChild).toBe(second);
    setItems(items().slice().reverse());
    krateFlushSync();
    expect(ul.textContent).toBe('0b1A');
  });
});

describe('krateList memory', () => {
  it('keeps nothing of removed rows under a component', () => {
    // Every effect state put into a set, to see which still hold the rows'.
    const states: Array<[Set<unknown>, { root?: boolean }]> = [];
    const add = Set.prototype.add;
    // Put back below, whatever happens.
    // oxlint-disable-next-line no-extend-native
    Set.prototype.add = function (v: unknown) {
      if (v && typeof v === 'object' && 'cleanups' in v) states.push([this, v as { root?: boolean }]);
      return add.call(this, v);
    };
    try {
      const [items, setItems] = createSignal<number[]>([]);
      const ul = document.createElement('ul');
      krateWithOwner(() => ul.appendChild(krateList(items, (i) => i, (i) => h('li', null, () => String((i as () => number)())), 1).mount()));
      setItems([1, 2, 3]);
      krateFlushSync();
      setItems([]);
      krateFlushSync();
      // A state is marked as a root after it is listed.
      const rows = states.filter(([, v]) => v.root);
      expect(rows).not.toHaveLength(0);
      expect(rows.filter(([set, v]) => set.has(v))).toHaveLength(0);
    } finally {
      // oxlint-disable-next-line no-extend-native
      Set.prototype.add = add;
    }
  });
});

describe('rows of one element', () => {
  const comments = (el: Node) => Array.from(el.childNodes).filter((n) => n.nodeType === 8).length;

  it('have no markers of their own, unlike rows of several nodes or a text', () => {
    const [items, setItems] = createSignal(['a', 'b', 'c']);
    const make = (render: (i: unknown) => unknown) => {
      const el = document.createElement('div');
      el.appendChild(krateList(items, (i) => i, render, 0).mount());
      return el;
    };
    const one = make((i) => h('p', null, String(i)));
    const two = make((i) => [h('i', null, String(i)), h('b', null, String(i))]);
    const text = make(String);
    expect([one, two, text].map(comments)).toEqual([2, 8, 8]);
    const last = one.lastElementChild;
    setItems(['c', 'x', 'a']);
    krateFlushSync();
    expect([one, two, text].map((e) => e.textContent)).toEqual(['cxa', 'ccxxaa', 'cxa']);
    expect([one, two, text].map(comments)).toEqual([2, 8, 8]);
    expect(one.firstElementChild).toBe(last);
    setItems([]);
    krateFlushSync();
    expect([one, two, text].map((e) => e.childNodes.length)).toEqual([2, 2, 2]);
  });

  it('end what they made when they go', () => {
    const [items, setItems] = createSignal([1, 2, 3]);
    const [n, setN] = createSignal(0);
    const gone: number[] = [];
    const read = vi.fn();
    const ul = document.createElement('ul');
    const row = (get: any) => {
      const id = get();
      onCleanup(() => gone.push(id));
      return h('li', null, h('span', null, () => (read(id), id + ':' + n())));
    };
    ul.appendChild(krateList(items, (i) => i, row, 1).mount());
    setItems([3]);
    krateFlushSync();
    expect(gone).toEqual([1, 2]);
    read.mockClear();
    setN(1);
    krateFlushSync();
    expect(read.mock.calls).toEqual([[3]]);
    expect(ul.textContent).toBe('3:1');
  });

  it('take an element that is in another row already', () => {
    const shared = document.createElement('li');
    const [items, setItems] = createSignal([1, 2]);
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items, (i) => i, () => shared, 0).mount());
    expect(ul.children).toHaveLength(1);
    setItems([2, 1, 3]);
    krateFlushSync();
    expect(ul.children).toHaveLength(1);
  });

  it('give the index to callbacks that ask for it', () => {
    const [items, setItems] = createSignal(['a', 'b']);
    const texts = (render: (get: any, at: any) => unknown) => {
      const ul = document.createElement('ul');
      ul.appendChild(krateList(items, (i) => i, render, 1).mount());
      return ul;
    };
    const two = texts((get, at) => h('li', null, () => at() + get()));
    const rest = texts((...args) => h('li', null, () => args[1]() + args[0]()));
    // One parameter by its length.
    const dflt = texts((get, at = () => 9) => h('li', null, String(at()) + get()));
    expect([two, rest, dflt].map((e) => e.textContent)).toEqual(['0a1b', '0a1b', '0a1b']);
    setItems(['b', 'a']);
    krateFlushSync();
    expect([two, rest].map((e) => e.textContent)).toEqual(['0b1a', '0b1a']);
  });

  const server = (html: string) => {
    const ul = document.createElement('div');
    ul.innerHTML = html;
    return ul;
  };

  it('adopt the element of the server, or put another in its place', () => {
    const el = server('<!--k:1;1--><p>a</p><p>b</p><!--/k:1;1-->');
    const [a, b] = Array.from(el.children);
    const [items, setItems] = createSignal(['a', 'b']);
    krateBindList(el.firstChild as Comment, items, (i) => i, (get: any) => h(get() === 'a' ? 'p' : 'h2', null, () => get()), 1);
    expect(comments(el)).toBe(2);
    expect(el.children[0]).toBe(a);
    expect(el.children[1]).not.toBe(b);
    expect(el.innerHTML).toBe('<!--k:1;1--><p>a</p><h2>b</h2><!--/k:1;1-->');
    setItems(['b', 'a']);
    krateFlushSync();
    expect(el.textContent).toBe('ba');
    expect(el.children[1]).toBe(a);
  });

  it('are rendered in place when adoption fails, and end what the failed one made', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const el = server('<!--k:1;1--><p>a</p><p>b</p><!--/k:1;1-->');
    const [items, setItems] = createSignal(['a', 'b']);
    const ended: string[] = [];
    let failed = false;
    const row = (get: any) => {
      const v = get();
      const mine = v + (v === 'a' && !failed ? '!' : '');
      onCleanup(() => ended.push(mine));
      if (mine === 'a!') {
        failed = true;
        throw new Error('no');
      }
      return h('p', null, () => get());
    };
    krateBindList(el.firstChild as Comment, items, (i) => i, row, 1);
    expect(ended).toEqual(['a!']);
    expect(el.innerHTML).toBe('<!--k:1;1--><p>a</p><p>b</p><!--/k:1;1-->');
    setItems(['b']);
    krateFlushSync();
    expect(ended).toEqual(['a!', 'a']);
    expect(el.textContent).toBe('b');
    spy.mockRestore();
  });

  it('move with their list when a branch that holds it is swapped, also with a hook that keeps elements', () => {
    const [items, setItems] = createSignal(['a', 'b']);
    const parent = document.createElement('div');
    const start = document.createComment('k:1');
    const end = document.createComment('/k:1');
    parent.append(start, krateList(items, (i) => i, (i) => h('p', null, String(i)), 0).mount(), end);
    document.body.appendChild(parent);
    krateSetExitHook({ exit: () => true });
    try {
      krateCondSwap(start, true, null);
      krateCondSwap(start, false, null);
      setItems(['c', 'b', 'a']);
      krateFlushSync();
      krateCondSwap(start, true, null);
      expect(parent.textContent).toBe('cba');
    } finally {
      krateSetExitHook(null);
      parent.remove();
    }
  });
});
