// The owner tree that follows component instances (attachOwner) and the
// errors routed through it: thrown values, effect errors and update loops.
import { describe, expect, it } from 'vitest';
import { createEffect, createSignal, krateFlushSync, untrack } from './signal.js';
import { createEffectDeps, krateWithOwner } from './effects.js';
import { attachOwner, componentOwner, createOwner, krateHandleError, setBoundary, type Owner } from './boundary.js';

function boundary(name: string): { owner: Owner; caught: string[] } {
  const caught: string[] = [];
  const owner = createOwner(name, componentOwner());
  setBoundary(owner, (err, info) => {
    caught.push(String((err as Error).message) + '|' + info.componentStack.trim().split('\n')[0].trim());
    return true;
  });
  attachOwner(owner);
  return { owner, caught };
}

const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

describe('owner tree following component instances', () => {
  it('finds the nearest attached owner from a descendant instance', () => {
    let inner: Owner | null = null;
    let outer: Owner | null = null;
    let found: Owner | null = null;
    krateWithOwner(() => {
      outer = boundary('Outer').owner;
      krateWithOwner(() => {
        inner = createOwner('Inner', componentOwner());
        attachOwner(inner);
        found = krateWithOwner(() => componentOwner()).value;
      });
    });
    expect(found).toBe(inner);
    expect(inner!.parent).toBe(outer);
    expect(componentOwner()).toBeNull();
  });

  it('routes a thrown value to the boundary of the instance', () => {
    let caught: string[] = [];
    let handled = false;
    krateWithOwner(() => {
      caught = boundary('Boundary').caught;
      handled = krateWithOwner(() => krateHandleError(new Error('boom'), undefined, 'Child')).value;
    });
    expect(handled).toBe(true);
    expect(caught).toEqual(['boom|at Child']);
    expect(krateHandleError(new Error('free'))).toBe(false);
  });

  it('routes hook effect errors of a descendant to the boundary', async () => {
    let caught: string[] = [];
    krateWithOwner(() => {
      caught = boundary('Boundary').caught;
      krateWithOwner(() => {
        createEffectDeps(() => {
          throw new Error('setup failed');
        }, () => [], 'layout');
      });
    });
    await tick();
    expect(caught.map((c) => c.split('|')[0])).toEqual(['setup failed']);
  });

  it('routes errors of effects created outside any owner through the instance', () => {
    let caught: string[] = [];
    const [n, setN] = createSignal(0);
    krateWithOwner(() => {
      caught = boundary('Boundary').caught;
      krateWithOwner(() => {
        createEffect(() => {
          if (n() > 0) throw new Error('binding failed');
        });
      });
    });
    setN(1);
    krateFlushSync();
    expect(caught.map((c) => c.split('|')[0])).toEqual(['binding failed']);
  });

  it('stops a layout effect update loop at the nesting limit, catchably', async () => {
    let caught: string[] = [];
    const [n, setN] = createSignal(0);
    let runs = 0;
    krateWithOwner(() => {
      caught = boundary('Boundary').caught;
      krateWithOwner(() => {
        createEffectDeps(
          () => {
            runs++;
            setN(untrack(n) + 1);
          },
          () => [n()],
          'layout',
        );
      });
    });
    for (let i = 0; i < 20 && caught.length === 0; i++) await tick();
    expect(caught.map((c) => c.split('|')[0].slice(0, 30))).toEqual(['Maximum update depth exceeded.']);
    const stopped = runs;
    expect(stopped).toBeGreaterThan(50);
    expect(stopped).toBeLessThan(60);
    await tick();
    expect(runs).toBe(stopped);
  });
});
