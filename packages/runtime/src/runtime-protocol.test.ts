// Renderer protocol: ref timing, ref scopes, owner-based context, bounded
// adoption and unmount ownership of non-element returns.
import { describe, expect, it } from 'vitest';
import { createEffect, createSignal, krateFlushSync, krateGetOwner, onCleanup } from './signal.js';
import { appendChild, adoptRange, adoptValue, disposeNode, h, krateOwn, withVNodes, type AdoptCursor, type KrateAdoptable } from './dom.js';
import { krateContextGetter, krateLookup, krateProvide, krateProvideContext, krateWithOwner } from './effects.js';
import { createContext } from './context.js';
import { krateRefsBatch, krateRefsCommit } from './refs.js';

describe('h() ref timing', () => {
  it('attaches a ref after the element has its children', () => {
    let seen = -1;
    const el = h('ul', { ref: (n: Element) => { seen = n.childNodes.length; } }, h('li', null, 'a'), h('li', null, 'b'));
    expect(seen).toBe(2);
    expect(el.childNodes).toHaveLength(2);
  });

  it('applies a select value once its options exist', () => {
    const sel = h('select', { value: 'b' }, h('option', { value: 'a' }, 'A'), h('option', { value: 'b' }, 'B')) as HTMLSelectElement;
    expect(sel.value).toBe('b');
    const dflt = h('select', { defaultValue: 'b' }, h('option', { value: 'a' }, 'A'), h('option', { value: 'b' }, 'B')) as HTMLSelectElement;
    expect(dflt.options[1].defaultSelected).toBe(true);
  });

  it('attaches batched refs once connected, children before parents', () => {
    const log: string[] = [];
    const host = document.createElement('div');
    document.body.appendChild(host);
    krateRefsBatch(() => {
      const tree = h('div', { ref: () => log.push('parent:' + host.isConnected) }, h('span', { ref: (n: Element) => log.push('child:' + n.isConnected) }));
      expect(log).toEqual([]);
      host.appendChild(tree);
    });
    expect(log).toEqual(['child:true', 'parent:true']);
    host.remove();
  });

  it('keeps a batched ref of a detached element until a later commit', () => {
    const log: string[] = [];
    let el!: Node;
    krateRefsBatch(() => {
      el = h('p', { ref: () => log.push('attached') });
    });
    expect(log).toEqual([]);
    document.body.appendChild(el);
    krateRefsCommit();
    expect(log).toEqual(['attached']);
    document.body.removeChild(el);
  });

  it('still attaches at once outside a batch', () => {
    const r = { current: null as unknown };
    const el = h('p', { ref: r });
    expect(r.current).toBe(el);
  });
});

describe('ref callback scope', () => {
  it('keeps effects a ref callback creates until the ref detaches', () => {
    const [n, setN] = createSignal(0);
    const seen: number[] = [];
    const el = h('p', {
      ref: (node: Element | null) => {
        if (node) createEffect(() => { seen.push(n()); });
      },
    });
    setN(1);
    krateFlushSync();
    expect(seen).toEqual([0, 1]);
    disposeNode(el);
    setN(2);
    krateFlushSync();
    expect(seen).toEqual([0, 1]);
  });

  it('does not subscribe the surrounding effect to what the ref reads', () => {
    const [n, setN] = createSignal(0);
    let runs = 0;
    createEffect(() => {
      runs++;
      h('p', { ref: () => { n(); } });
    });
    setN(1);
    krateFlushSync();
    expect(runs).toBe(1);
  });
});

describe('owner-based context', () => {
  it('finds values provided to an ancestor instance, not to siblings', () => {
    const key = {};
    const outer = krateWithOwner(() => {
      krateProvide(key, 'outer');
      const inner = krateWithOwner(() => {
        krateProvide(key, 'inner');
        return krateWithOwner(() => krateLookup(key)).value;
      });
      const sibling = krateWithOwner(() => krateLookup(key)).value;
      return [inner.value, sibling];
    });
    expect(outer.value).toEqual(['inner', 'outer']);
    expect(krateLookup(key)).toBeUndefined();
  });

  it('resolves context by instance and keeps the provided getter live', () => {
    const Ctx = createContext('default');
    const [v, setV] = createSignal('a');
    let later: (() => string) | null = null;
    krateWithOwner(() => {
      krateProvideContext(Ctx, v);
      const owner = krateGetOwner();
      later = krateWithOwner(() => krateContextGetter(Ctx)).value;
      expect(krateLookup(Ctx, owner)).toBe(v);
    });
    expect(later!()).toBe('a');
    setV('b');
    expect(later!()).toBe('b');
    expect(krateContextGetter(Ctx)()).toBe('default');
  });

  it('renders context shorthand through the current provider', () => {
    const Ctx = createContext('default');
    const child = document.createElement('span');
    let current = '';
    Ctx.Provider = props => {
      current = props.value;
      return props.children;
    };
    expect(Ctx({ value: 'live', children: child })).toBe(child);
    expect(current).toBe('live');
  });

  it('falls back to a stack provider', () => {
    const Ctx = createContext(1);
    let got: (() => number) | null = null;
    Ctx.Provider({ value: 2, get children() { got = krateContextGetter(Ctx); return null; } });
    expect(got!()).toBe(2);
  });
});

describe('bounded adoption', () => {
  it('adopts between comment markers without claiming past the end', () => {
    const host = document.createElement('div');
    host.innerHTML = 'x<!--s--><b>1</b><!--e-->tail';
    const s = host.childNodes[1];
    const e = host.childNodes[3];
    const tree = withVNodes(() => [h('b', null, '1'), 'more']);
    adoptRange(tree, s, e);
    expect(host.innerHTML).toBe('x<!--s--><b>1</b>more<!--e-->tail');
  });

  it('removes what is left in the range', () => {
    const host = document.createElement('div');
    host.innerHTML = '<!--s--><i>a</i><i>b</i><!--e--><i>c</i>';
    const tree = withVNodes(() => h('i', null, 'a'));
    adoptRange(tree, host.childNodes[0], host.childNodes[3]);
    expect(host.innerHTML).toBe('<!--s--><i>a</i><!--e--><i>c</i>');
  });

  it('passes over and keeps markup a build plugin added', () => {
    const host = document.createElement('div');
    host.innerHTML = '<!--s--><!--krate:plugin--><div class="banner">hi</div><!--/krate:plugin--><main>a</main><!--krate:plugin--><i>x</i><!--/krate:plugin--><!--e-->';
    const tree = withVNodes(() => h('main', null, 'a'));
    const main = host.querySelector('main');
    adoptRange(tree, host.childNodes[0], host.childNodes[host.childNodes.length - 1]);
    expect(host.querySelector('main')).toBe(main);
    expect(host.innerHTML).toBe('<!--s--><!--krate:plugin--><div class="banner">hi</div><!--/krate:plugin--><main>a</main><!--krate:plugin--><i>x</i><!--/krate:plugin--><!--e-->');
  });

  it('stops text and element claims at the cursor end', () => {
    const host = document.createElement('div');
    host.innerHTML = '<!--e-->text<p></p>';
    const c: AdoptCursor = { parent: host, next: host.firstChild, end: host.firstChild };
    adoptValue(withVNodes(() => ['text', h('p', null)]), c);
    expect(host.innerHTML).toBe('text<p></p><!--e-->text<p></p>');
  });
});

describe('unmount ownership of non-element returns', () => {
  function region(content: () => Node): KrateAdoptable & { owner?: unknown } {
    const a: KrateAdoptable & { owner?: unknown } = {
      __ka: 1,
      mount() {
        a.owner = krateGetOwner();
        const f = document.createDocumentFragment();
        f.appendChild(document.createComment(''));
        f.appendChild(content());
        return f;
      },
      adopt() {},
    };
    return a;
  }

  it('unmounts a component that returned a region with the region', () => {
    const log: string[] = [];
    let owner: unknown;
    const value = h(() => {
      owner = krateGetOwner();
      onCleanup(() => log.push('unmounted'));
      return region(() => document.createTextNode('hi')) as unknown as Node;
    }, null) as unknown as KrateAdoptable & { owner?: unknown };
    const host = document.createElement('div');
    host.appendChild(h('div', null, value));
    expect(value.owner).toBe(owner);
    expect(host.textContent).toBe('hi');
    disposeNode(host);
    expect(log).toEqual(['unmounted']);
  });

  it('krateOwn ties an owner created by a renderer', () => {
    const log: string[] = [];
    const { value, owner } = krateWithOwner(() => {
      onCleanup(() => log.push('gone'));
      return region(() => document.createElement('i'));
    });
    const host = document.createElement('div');
    host.appendChild(h('div', null, krateOwn(value, owner)));
    disposeNode(host);
    expect(log).toEqual(['gone']);
  });
});

describe('adopting server innerHTML', () => {
  it('keeps the server nodes of dangerouslySetInnerHTML', () => {
    const host = document.createElement('div');
    // The source string and the browser's serialization differ (quotes,
    // void tags); adoption must not rebuild the content.
    host.innerHTML = '<div class="md"><p id="a">x<br>y</p><input checked disabled></div>';
    const p = host.querySelector('#a');
    const c: AdoptCursor = { parent: host, next: host.firstChild };
    adoptValue(
      withVNodes(() =>
        h('div', { class: 'md', dangerouslySetInnerHTML: { __html: '<p id="a">x<br/>y</p><input checked="" disabled="" />' } }),
      ),
      c,
    );
    expect(host.querySelector('#a')).toBe(p);
    expect(host.querySelectorAll('p')).toHaveLength(1);
  });
});

describe('metadata placement', () => {
  it('passes the SVG parent through an adoptable fragment', () => {
    const title: KrateAdoptable = {
      __ka: 1,
      mount(parent) {
        const fragment = document.createDocumentFragment();
        appendChild(fragment, withVNodes(() => h('title', null, 'Tip')), parent);
        return fragment;
      },
      adopt() {},
    };
    const svg = h('svg', null, title);
    expect((svg.firstChild as Element).namespaceURI).toBe('http://www.w3.org/2000/svg');
  });

  it('leaves noscript text inert during adoption', () => {
    const host = document.createElement('div');
    const el = document.createElement('noscript');
    el.textContent = '<meta name="fallback">';
    host.appendChild(el);
    adoptValue(withVNodes(() => h('noscript', null, h('meta', { name: 'fallback' }))), { parent: host, next: el });
    expect(el.childElementCount).toBe(0);
    expect(el.textContent).toBe('<meta name="fallback">');
  });
});

describe('the children prop', () => {
  it('is absent when a component gets none, as in React', () => {
    const seen: unknown[] = [];
    const C = (props: Record<string, unknown>) => {
      seen.push('children' in props, props.children);
      return h('p', null);
    };
    h(C as never, null);
    h(C as never, {}, 'x');
    expect(seen).toEqual([false, undefined, true, ['x']]);
  });
});
