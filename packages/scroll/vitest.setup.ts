// A manual frame clock: tests advance animations with lenis.raf(time) or
// flushFrames(), so requestAnimationFrame callbacks only run when asked.
const frames = new Map<number, FrameRequestCallback>();
let nextId = 1;

globalThis.requestAnimationFrame = (cb: FrameRequestCallback): number => {
  const id = nextId++;
  frames.set(id, cb);
  return id;
};
globalThis.cancelAnimationFrame = (id: number): void => {
  frames.delete(id);
};

/** Run the queued animation frame callbacks once, at `time`. */
(globalThis as Record<string, unknown>).flushFrames = (time: number): void => {
  const queued = [...frames.values()];
  frames.clear();
  for (const cb of queued) cb(time);
};
