// Small numeric and functional helpers of the engine. Ported from
// motion-utils (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

export type Easing = (v: number) => number;

/** Returns its argument (the linear easing). */
export const noop = <T>(v: T): T => v;

export const clamp = (min: number, max: number, v: number): number => (v > max ? max : v < min ? min : v);

/** Progress of `value` between `from` and `to`, not clamped. */
export const progress = (from: number, to: number, value: number): number => {
  const d = to - from;
  return d === 0 ? 1 : (value - from) / d;
};

export const mixNumber = (from: number, to: number, p: number): number => from + (to - from) * p;

export const wrap = (min: number, max: number, v: number): number => {
  const size = max - min;
  return ((((v - min) % size) + size) % size) + min;
};

/** Composes functions left to right. */
export const distance = (a: number, b: number): number => Math.abs(a - b);

export function distance2D(a: { x: number; y: number }, b: { x: number; y: number }): number {
  return Math.sqrt(distance(a.x, b.x) ** 2 + distance(a.y, b.y) ** 2);
}

export const pipe = (...fns: Array<(v: any) => any>): ((v: any) => any) => fns.reduce((a, b) => (v: any) => b(a(v)));

export const secondsToMilliseconds = (s: number): number => s * 1000;
export const millisecondsToSeconds = (ms: number): number => ms / 1000;

export function velocityPerSecond(velocity: number, frameDuration: number): number {
  return frameDuration ? velocity * (1000 / frameDuration) : 0;
}

export const isNumericalString = (v: string): boolean => /^-?(?:\d+(?:\.\d+)?|\.\d+)$/u.test(v);
export const isZeroValueString = (v: string): boolean => /^0[^.\s]+$/u.test(v);

export function isObject(v: unknown): v is Record<string, any> {
  return typeof v === 'object' && v !== null;
}

export function addUniqueItem<T>(arr: T[], item: T): void {
  if (!arr.includes(item)) arr.push(item);
}

export function removeItem<T>(arr: T[], item: T): void {
  const i = arr.indexOf(item);
  if (i !== -1) arr.splice(i, 1);
}

export function moveItem<T>([...arr]: T[], from: number, to: number): T[] {
  const start = from < 0 ? arr.length + from : from;
  if (start >= 0 && start < arr.length) {
    const end = to < 0 ? arr.length + to : to;
    const [item] = arr.splice(from, 1);
    arr.splice(end, 0, item);
  }
  return arr;
}

export function memo<T>(fn: () => T): () => T {
  let result: T | undefined;
  return () => {
    if (result === undefined) result = fn();
    return result;
  };
}

type Handler = (a?: any, b?: any, c?: any) => void;

/** An ordered set of handlers; a handler removed while notifying is skipped. */
export class SubscriptionManager<H extends Handler = Handler> {
  subscriptions: H[] = [];

  add(handler: H): () => void {
    addUniqueItem(this.subscriptions, handler);
    return () => removeItem(this.subscriptions, handler);
  }

  notify(a?: Parameters<H>[0], b?: Parameters<H>[1], c?: Parameters<H>[2]): void {
    const n = this.subscriptions.length;
    if (!n) return;
    if (n === 1) {
      this.subscriptions[0](a, b, c);
      return;
    }
    for (let i = 0; i < n; i++) {
      const h = this.subscriptions[i];
      if (h) h(a, b, c);
    }
  }

  getSize(): number {
    return this.subscriptions.length;
  }

  clear(): void {
    this.subscriptions.length = 0;
  }
}

const warned = new Set<string>();

/** Logs `message` once per page when `condition` is false. */
export function warnOnce(condition: boolean, message: string): void {
  if (condition || warned.has(message)) return;
  warned.add(message);
  if (typeof console !== 'undefined') console.warn('@krate/motion: ' + message);
}

/** Engine-wide switches (tests use manual timing; reduced motion can be forced). */
export const MotionGlobalConfig: {
  skipAnimations?: boolean;
  useManualTiming?: boolean;
  instantAnimations?: boolean;
  mix?: (from: any, to: any) => (p: number) => any;
} = {};
