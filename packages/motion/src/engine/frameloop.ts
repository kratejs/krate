// The shared, batched frame loop: every motion value, animation and gesture
// schedules work into ordered steps of one requestAnimationFrame callback, so
// DOM reads and writes of a frame are grouped (read before render). Ported
// from motion-dom (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { MotionGlobalConfig, noop } from './utils.js';

export interface FrameData {
  delta: number;
  timestamp: number;
  isProcessing: boolean;
}

export type Process = (data: FrameData) => void;
export type StepId = 'setup' | 'read' | 'resolveKeyframes' | 'preUpdate' | 'update' | 'preRender' | 'render' | 'postRender';

export const stepsOrder: StepId[] = ['setup', 'read', 'resolveKeyframes', 'preUpdate', 'update', 'preRender', 'render', 'postRender'];

export interface Step {
  schedule(process: Process, keepAlive?: boolean, immediate?: boolean): Process;
  cancel(process: Process): void;
  process(data: FrameData): void;
}

export type Batcher = Record<StepId, (process: Process, keepAlive?: boolean, immediate?: boolean) => Process>;

function createRenderStep(runNextFrame: () => void): Step {
  let thisFrame = new Set<Process>();
  let nextFrame = new Set<Process>();
  let isProcessing = false;
  let flushNextFrame = false;
  const toKeepAlive = new WeakSet<Process>();
  let latest: FrameData = { delta: 0, timestamp: 0, isProcessing: false };
  function trigger(cb: Process): void {
    if (toKeepAlive.has(cb)) {
      step.schedule(cb);
      runNextFrame();
    }
    cb(latest);
  }
  const step: Step = {
    schedule(cb, keepAlive = false, immediate = false) {
      const queue = immediate && isProcessing ? thisFrame : nextFrame;
      if (keepAlive) toKeepAlive.add(cb);
      queue.add(cb);
      return cb;
    },
    cancel(cb) {
      nextFrame.delete(cb);
      toKeepAlive.delete(cb);
    },
    process(data) {
      latest = data;
      if (isProcessing) {
        flushNextFrame = true;
        return;
      }
      isProcessing = true;
      [thisFrame, nextFrame] = [nextFrame, thisFrame];
      thisFrame.forEach(trigger);
      thisFrame.clear();
      isProcessing = false;
      if (flushNextFrame) {
        flushNextFrame = false;
        step.process(data);
      }
    },
  };
  return step;
}

const maxElapsed = 40;

export function createRenderBatcher(scheduleNextBatch: (cb: () => void) => void, allowKeepAlive: boolean) {
  let runNextFrame = false;
  let useDefaultElapsed = true;
  const state: FrameData = { delta: 0, timestamp: 0, isProcessing: false };
  const flag = (): void => {
    runNextFrame = true;
  };
  const steps = {} as Record<StepId, Step>;
  for (const key of stepsOrder) steps[key] = createRenderStep(flag);
  const processBatch = (): void => {
    const timestamp = MotionGlobalConfig.useManualTiming ? state.timestamp : performance.now();
    runNextFrame = false;
    if (!MotionGlobalConfig.useManualTiming) {
      state.delta = useDefaultElapsed ? 1000 / 60 : Math.max(Math.min(timestamp - state.timestamp, maxElapsed), 1);
    }
    state.timestamp = timestamp;
    state.isProcessing = true;
    for (const key of stepsOrder) steps[key].process(state);
    state.isProcessing = false;
    if (runNextFrame && allowKeepAlive) {
      useDefaultElapsed = false;
      scheduleNextBatch(processBatch);
    }
  };
  const wake = (): void => {
    runNextFrame = true;
    useDefaultElapsed = true;
    if (!state.isProcessing) scheduleNextBatch(processBatch);
  };
  const schedule = {} as Batcher;
  for (const key of stepsOrder) {
    schedule[key] = (process, keepAlive = false, immediate = false) => {
      if (!runNextFrame) wake();
      return steps[key].schedule(process, keepAlive, immediate);
    };
  }
  const cancel = (process: Process): void => {
    for (const key of stepsOrder) steps[key].cancel(process);
  };
  return { schedule, cancel, state, steps, processBatch };
}

const raf = typeof requestAnimationFrame !== 'undefined' ? (cb: () => void) => requestAnimationFrame(cb) : noop;
const loop = /*@__PURE__*/ createRenderBatcher(raf as (cb: () => void) => void, true);

/** Schedules work in a step of the next frame: `frame.update(cb)`, `frame.render(cb, true)` (keep alive). */
export const frame: Batcher = loop.schedule;
/** Cancels a callback scheduled with `frame`. */
export const cancelFrame: (process: Process) => void = loop.cancel;
/** Timing of the frame being processed (`delta`, `timestamp` in ms). */
export const frameData: FrameData = loop.state;
export const frameSteps: Record<StepId, Step> = loop.steps;

const micro = /*@__PURE__*/ createRenderBatcher(
  typeof queueMicrotask !== 'undefined' ? queueMicrotask : (cb: () => void) => Promise.resolve().then(cb),
  false,
);
export const microtask: Batcher = micro.schedule;
export const cancelMicrotask: (process: Process) => void = micro.cancel;

let now: number | undefined;
function clearTime(): void {
  now = undefined;
}

/** A clock that stays the same within one synchronous block (the frame time while a frame runs). */
export const time = {
  now(): number {
    if (now === undefined) {
      time.set(frameData.isProcessing || MotionGlobalConfig.useManualTiming ? frameData.timestamp : performance.now());
    }
    return now as number;
  },
  set(t: number): void {
    now = t;
    if (typeof queueMicrotask !== 'undefined') queueMicrotask(clearTime);
    else void Promise.resolve().then(clearTime);
  },
};

/** Runs every step of a frame now (tests drive time with useManualTiming). */
export function flushFrame(timestamp?: number): void {
  if (timestamp !== undefined) {
    loop.state.delta = timestamp - loop.state.timestamp;
    loop.state.timestamp = timestamp;
    time.set(timestamp);
  }
  loop.processBatch();
}

/**
 * Calls `callback` on the frame loop once `timeout` milliseconds have passed,
 * with the overshoot in milliseconds. Returns a function that cancels it.
 */
export function delay(callback: (overshoot: number) => void, timeout: number): () => void {
  const start = time.now();
  const check: Process = ({ timestamp }) => {
    const elapsed = timestamp - start;
    if (elapsed >= timeout) {
      cancelFrame(check);
      callback(elapsed - timeout);
    }
  };
  frame.setup(check, true);
  return () => cancelFrame(check);
}
