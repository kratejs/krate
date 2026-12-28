(() => {
  const cycle = {};
  cycle.self = cycle;
  globalThis.cycleRef = new WeakRef(cycle);
  globalThis.kept = {};
  globalThis.keptRef = new WeakRef(globalThis.kept);
  return [globalThis.cycleRef.deref() === cycle, globalThis.keptRef.deref() === globalThis.kept];
})()
