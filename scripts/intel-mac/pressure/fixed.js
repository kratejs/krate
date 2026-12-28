(() => {
  // One synchronous task, while the document is beyond the old 10 s cap.
  // No manual GC, allocator hooks, OS pressure or process-wide changes.
  setTimeout(() => {
    const target = {};
    target.self = target;
    globalThis.pressureCycle = new WeakRef(target);
  }, 9000);
  setTimeout(() => {
    const now = () => performance.timeOrigin + performance.now();
    const stats = { start: now(), aliveBefore: globalThis.pressureCycle.deref() !== undefined, clearedAtMiB: null };
    for (let i = 1; i <= 64; i++) {
      const cycle = { data: new Uint8Array(1024 * 1024) };
      cycle.self = cycle;
      if (i === 64) globalThis.lastAllocation = new WeakRef(cycle.data);
      for (let j = 0; j < cycle.data.length; j += 4096) cycle.data[j] = i;
      if (!globalThis.pressureCycle.deref() && !stats.clearedAtMiB) {
        stats.clearedAtMiB = i;

      }
    }
    stats.finish = now();
    globalThis.allocations = stats;
  }, 9300);
  return true;
})()
