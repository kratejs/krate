import { describe, expect, it, vi } from 'vitest';
import { debounced } from './canvas.js';

describe('debounced', () => {
  // A resize (debounce 0) must reach the renderer in a task of its own, not in
  // the ResizeObserver callback, which runs before the frame is painted.
  it('runs a 0 ms resize in a later task, once for several calls', async () => {
    const fn = vi.fn();
    const run = debounced(fn, 0);
    run();
    run();
    expect(fn).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(fn).not.toHaveBeenCalled();
    await vi.waitFor(() => expect(fn).toHaveBeenCalledTimes(1), { timeout: 30_000 });
    run();
    await vi.waitFor(() => expect(fn).toHaveBeenCalledTimes(2), { timeout: 30_000 });
    run.cancel();
  });

  it('does not run after cancel', async () => {
    const fn = vi.fn();
    const run = debounced(fn, 0);
    run();
    run.cancel();
    await new Promise((r) => setTimeout(r, 10));
    expect(fn).not.toHaveBeenCalled();
  });

  it('waits out a debounce', async () => {
    vi.useFakeTimers();
    try {
      const fn = vi.fn();
      const run = debounced(fn, 20);
      run();
      vi.advanceTimersByTime(15);
      run();
      vi.advanceTimersByTime(19);
      expect(fn).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(fn).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });
});
