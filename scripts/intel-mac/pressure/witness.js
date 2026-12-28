(() => {
  const cycle = {};
  cycle.self = cycle;
  globalThis.cycleRef = new WeakRef(cycle);
  globalThis.kept = {};
  globalThis.keptRef = new WeakRef(globalThis.kept);
  return [cycleRef.deref() === cycle, keptRef.deref() === kept];
})()
