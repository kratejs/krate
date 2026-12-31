import { afterEach, describe, expect, it, vi } from 'vitest';
import { createEffectDeps } from './effects.js';

afterEach(() => vi.unstubAllGlobals());

const task = () => new Promise<void>((ok) => setTimeout(ok, 20));

describe('passive effects', () => {
  it.each([
    ['a timer where a channel would keep the process alive', false],
    ['a message in a browser', true],
  ])('run in a later task: %s', async (_name, browser) => {
    const timers = vi.spyOn(globalThis, 'setTimeout');
    if (browser) vi.stubGlobal('setImmediate', undefined);
    const seen: string[] = [];
    const mount = (name: string) => createEffectDeps(() => void seen.push(name), () => [], 'passive');
    mount('a');
    mount('b');
    // The commit is in a microtask.
    for (let i = 0; i < 5; i++) await Promise.resolve();
    expect(seen).toEqual([]);
    const timed = timers.mock.calls.length;
    timers.mockRestore();
    await task();
    expect(seen).toEqual(['a', 'b']);
    expect(timed > 0).toBe(!browser);
    // The channel is used again.
    mount('c');
    await task();
    expect(seen).toEqual(['a', 'b', 'c']);
  });
});
