import { afterEach, describe, expect, it, vi } from 'vitest';
import { clearNodes, h, krateSetExitHook, krateTrackNode, type KrateExitHook } from './dom.js';
import { krateList } from './list.js';
import { krateCondSwap } from './slots.js';
import { createSignal, krateFlushSync } from './signal.js';

// An exit hook keeps a leaving element in the document until its exit
// animation calls done (AnimatePresence in @krate/motion).

afterEach(() => krateSetExitHook(null));

function keepTagged(tag: string): { hook: KrateExitHook; pending: Array<() => void>; cancelled: Element[] } {
  const pending: Array<() => void> = [];
  const cancelled: Element[] = [];
  const hook: KrateExitHook = {
    exit(el, done) {
      if (el.localName !== tag) return false;
      pending.push(done);
      return true;
    },
    cancel(el) {
      cancelled.push(el);
    },
  };
  return { hook, pending, cancelled };
}

describe('exit hook', () => {
  it('keeps an element a cleared region removes until done, then disposes it', () => {
    const { hook, pending } = keepTagged('section');
    krateSetExitHook(hook);
    const parent = document.createElement('div');
    const start = document.createComment('k');
    const end = document.createComment('/k');
    const section = document.createElement('section');
    const span = document.createElement('span');
    const disposed = vi.fn();
    krateTrackNode(section, disposed);
    parent.append(start, section, span, end);
    clearNodes(start, end);
    expect(span.parentNode).toBeNull();
    expect(section.parentNode).toBe(parent);
    expect(disposed).not.toHaveBeenCalled();
    pending[0]();
    expect(section.parentNode).toBeNull();
    expect(disposed).toHaveBeenCalledTimes(1);
    pending[0]();
    expect(disposed).toHaveBeenCalledTimes(1);
  });

  it('keeps a removed list row element while the other rows update', () => {
    const { hook, pending } = keepTagged('li');
    krateSetExitHook(hook);
    const [items, setItems] = createSignal(['a', 'b', 'c']);
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items, (i) => i, (i) => h('li', null, String(i)), 0).mount());
    setItems(['a', 'c']);
    krateFlushSync();
    expect(Array.from(ul.querySelectorAll('li')).map((li) => li.textContent)).toEqual(['a', 'b', 'c']);
    expect(pending).toHaveLength(1);
    pending[0]();
    expect(ul.textContent).toBe('ac');
  });

  it('removes at once without a hook or when the hook declines', () => {
    const [items, setItems] = createSignal(['a', 'b']);
    const ul = document.createElement('ul');
    ul.appendChild(krateList(items, (i) => i, (i) => h('li', null, String(i)), 0).mount());
    setItems(['b']);
    krateFlushSync();
    expect(ul.textContent).toBe('b');
    const { hook } = keepTagged('section');
    krateSetExitHook(hook);
    setItems([]);
    krateFlushSync();
    expect(ul.textContent).toBe('');
  });

  it('keeps an element of a conditional branch swapped out, and restores it when shown again', () => {
    const { hook, pending, cancelled } = keepTagged('section');
    krateSetExitHook(hook);
    const parent = document.createElement('div');
    const start = document.createComment('k:1');
    const end = document.createComment('/k:1');
    const section = document.createElement('section');
    parent.append(start, section, end);
    document.body.appendChild(parent);
    krateCondSwap(start, true, null);
    krateCondSwap(start, false, null);
    // Still shown while it leaves; the hidden branch holds a placeholder.
    expect(section.parentNode).toBe(parent);
    krateCondSwap(start, true, null);
    expect(cancelled).toEqual([section]);
    expect(section.parentNode).toBe(parent);
    // A later exit that finishes moves it into the detached branch.
    krateCondSwap(start, false, null);
    expect(pending).toHaveLength(2);
    pending[1]();
    expect(section.isConnected).toBe(false);
    krateCondSwap(start, true, null);
    expect(section.parentNode).toBe(parent);
    parent.remove();
  });
});

describe('krateWithContexts', () => {
  it('skips an entry whose context is not declared', async () => {
    const { createContext, krateWithContexts } = await import('./context.js');
    const Ctx = createContext('a');
    const seen = krateWithContexts([[undefined as any, () => 'x'], [Ctx, () => 'b']], () => Ctx.useContext());
    expect(seen).toBe('b');
  });
});
