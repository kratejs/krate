// MotionValue: a value with velocity tracking and change/animation events.
// It writes to nothing by itself; nodes subscribe to it and render on the
// shared frame loop. Ported from motion-dom (MIT, Copyright (c) 2018 Framer
// B.V.), see NOTICE.

import { cancelFrame, frame, time } from './frameloop.js';
import { SubscriptionManager, velocityPerSecond, warnOnce } from './utils.js';

const MAX_VELOCITY_DELTA = 30;
const isFloat = (v: unknown): boolean => !isNaN(parseFloat(v as string));

export interface AnimationPlaybackControls {
  time: number;
  speed: number;
  startTime: number | null;
  state: string;
  duration: number;
  iterationDuration?: number;
  stop(): void;
  play(): void;
  pause(): void;
  complete(): void;
  cancel(): void;
  then(onResolve: () => void, onReject?: () => void): Promise<void>;
  finished: Promise<any>;
  attachTimeline?(timeline: any): () => void;
}

export type StartAnimation = (complete: () => void) => AnimationPlaybackControls | undefined;

export interface MotionValueEventCallbacks<V> {
  change: (latest: V) => void;
  animationStart: () => void;
  animationComplete: () => void;
  animationCancel: () => void;
  destroy: () => void;
  renderRequest: () => void;
}

/** Values collected while a transformValue computes its first value. */
export const collectMotionValues: { current: MotionValue<any>[] | undefined } = { current: undefined };

/** A value Motion can animate, with velocity and change subscribers. */
export class MotionValue<V = any> {
  current!: V;
  prev: V | undefined;
  prevFrameValue: V | undefined;
  updatedAt!: number;
  prevUpdatedAt: number | undefined;
  canTrackVelocity: boolean | null = null;
  events: { [K in keyof MotionValueEventCallbacks<V>]?: SubscriptionManager<MotionValueEventCallbacks<V>[K]> } = {};
  animation?: AnimationPlaybackControls;
  hasAnimated = false;
  owner?: any;
  dependents?: Set<MotionValue<any>>;
  private passiveEffect?: (v: V, set: (v: V) => void) => void;
  private stopPassiveEffect?: () => void;

  constructor(init: V, options: { owner?: any } = {}) {
    this.setCurrent(init);
    this.owner = options.owner;
  }

  updateAndNotify = (v: V): void => {
    const now = time.now();
    if (this.updatedAt !== now) this.setPrevFrameValue();
    this.prev = this.current;
    this.setCurrent(v);
    if (this.current !== this.prev) {
      this.events.change?.notify(this.current);
      if (this.dependents) for (const d of this.dependents) d.dirty();
    }
  };

  setCurrent(current: V): void {
    this.current = current;
    this.updatedAt = time.now();
    if (this.canTrackVelocity === null && current !== undefined) this.canTrackVelocity = isFloat(this.current);
  }

  setPrevFrameValue(prev: V = this.current): void {
    this.prevFrameValue = prev;
    this.prevUpdatedAt = this.updatedAt;
  }

  /** @deprecated use `on("change", cb)` */
  onChange(cb: (v: V) => void): () => void {
    warnOnce(false, 'value.onChange(callback) is deprecated. Switch to value.on("change", callback).');
    return this.on('change', cb);
  }

  on<E extends keyof MotionValueEventCallbacks<V>>(event: E, cb: MotionValueEventCallbacks<V>[E]): () => void {
    if (!this.events[event]) (this.events as any)[event] = new SubscriptionManager();
    const unsubscribe = (this.events[event] as SubscriptionManager<any>).add(cb);
    if (event === 'change') {
      return () => {
        unsubscribe();
        // No change listener left at the next frame: nothing shows the
        // value, so its animation stops.
        frame.read(() => {
          if (!this.events.change!.getSize()) this.stop();
        });
      };
    }
    return unsubscribe;
  }

  clearListeners(): void {
    for (const key in this.events) (this.events as any)[key].clear();
  }

  /** Puts a function between `set` and the value (useSpring uses it to animate). */
  attach(passiveEffect: (v: V, set: (v: V) => void) => void, stopPassiveEffect: () => void): void {
    this.passiveEffect = passiveEffect;
    this.stopPassiveEffect = stopPassiveEffect;
  }

  set(v: V): void {
    if (!this.passiveEffect) this.updateAndNotify(v);
    else this.passiveEffect(v, this.updateAndNotify);
  }

  setWithVelocity(prev: V, current: V, delta: number): void {
    this.set(current);
    this.prev = undefined;
    this.prevFrameValue = prev;
    this.prevUpdatedAt = this.updatedAt - delta;
  }

  /** Sets the value, stops its animation and resets its velocity to 0. */
  jump(v: V, endAnimation = true): void {
    this.updateAndNotify(v);
    this.prev = v;
    this.prevUpdatedAt = this.prevFrameValue = undefined;
    if (endAnimation) this.stop();
    if (this.stopPassiveEffect) this.stopPassiveEffect();
  }

  dirty(): void {
    this.events.change?.notify(this.current);
  }

  addDependent(d: MotionValue<any>): void {
    (this.dependents ||= new Set()).add(d);
  }

  removeDependent(d: MotionValue<any>): void {
    this.dependents?.delete(d);
  }

  get(): V {
    if (collectMotionValues.current) collectMotionValues.current.push(this);
    return this.current;
  }

  getPrevious(): V | undefined {
    return this.prev;
  }

  /** Velocity in units per second (0 for non-numeric values). */
  getVelocity(): number {
    const now = time.now();
    if (!this.canTrackVelocity || this.prevFrameValue === undefined || now - this.updatedAt > MAX_VELOCITY_DELTA) return 0;
    const delta = Math.min(this.updatedAt - (this.prevUpdatedAt as number), MAX_VELOCITY_DELTA);
    return velocityPerSecond(parseFloat(this.current as any) - parseFloat(this.prevFrameValue as any), delta);
  }

  start(startAnimation: StartAnimation): Promise<void> {
    this.stop();
    return new Promise<void>((resolve) => {
      this.hasAnimated = true;
      this.animation = startAnimation(resolve);
      this.events.animationStart?.notify();
    }).then(() => {
      this.events.animationComplete?.notify();
      this.clearAnimation();
    });
  }

  stop(): void {
    if (this.animation) {
      this.animation.stop();
      this.events.animationCancel?.notify();
    }
    this.clearAnimation();
  }

  isAnimating(): boolean {
    return !!this.animation;
  }

  clearAnimation(): void {
    delete this.animation;
  }

  destroy(): void {
    this.dependents?.clear();
    this.events.destroy?.notify();
    this.clearListeners();
    this.stop();
    if (this.stopPassiveEffect) this.stopPassiveEffect();
  }
}

/** Creates a MotionValue. */
export function motionValue<V>(init: V, options?: { owner?: any }): MotionValue<V> {
  return new MotionValue(init, options);
}

export const isMotionValue = (v: unknown): v is MotionValue => Boolean(v && (v as MotionValue).getVelocity);

/** Sets `output` from `getLatest` (before render) whenever one of `inputs` changes. */
export function subscribeValue(inputs: MotionValue<any>[], output: MotionValue<any>, getLatest: () => any): void {
  const update = (): void => output.set(getLatest());
  const schedule = (): void => {
    frame.preRender(update, false, true);
  };
  const subs = inputs.map((v) => v.on('change', schedule));
  output.on('destroy', () => {
    subs.forEach((u) => u());
    cancelFrame(update);
  });
}

/** A MotionValue computed from the motion values `fn` reads, recomputed when they change. */
export function transformValue<O>(fn: () => O): MotionValue<O> {
  const collected: MotionValue<any>[] = [];
  collectMotionValues.current = collected;
  const initial = fn();
  collectMotionValues.current = undefined;
  const value = motionValue(initial);
  subscribeValue(collected, value, fn);
  return value;
}
