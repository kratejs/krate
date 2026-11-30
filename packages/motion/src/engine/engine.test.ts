import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  anticipate,
  backIn,
  backInOut,
  backOut,
  circIn,
  circInOut,
  circOut,
  cubicBezier,
  easeIn,
  easeInOut,
  easeOut,
  linear,
  mirrorEasing,
  reverseEasing,
  steps,
} from './easing.js';
import { cancelFrame, delay, flushFrame, frame, frameData } from './frameloop.js';
import { calcGeneratorDuration, generateLinearEasing, inertia, keyframes, spring } from './generators.js';
import { motionValue } from './motion-value.js';
import { animate, stagger } from './animate.js';
import { interpolate, mix, mixColor, mixComplex, transform } from './values.js';
import { clamp, distance, distance2D, MotionGlobalConfig, pipe, wrap } from './utils.js';
import { buildTransform, buildHTMLStyles, buildSVGAttrs, createRenderState } from './render.js';
import { springMotionValue, transformMotionValue, velocityMotionValue, motionTemplate } from './factories.js';

let now = 0;
beforeEach(() => {
  MotionGlobalConfig.useManualTiming = true;
  now = 0;
  frameData.timestamp = 0;
  flushFrame(0);
});
afterEach(() => {
  MotionGlobalConfig.useManualTiming = false;
});

/** Advances the frame loop by `ms` in 1000/60 steps. */
function advance(ms: number): void {
  const end = now + ms;
  while (now < end) {
    now = Math.min(end, now + 1000 / 60);
    flushFrame(now);
  }
}

const flushMicrotasks = () => new Promise<void>((r) => setTimeout(r, 0));

describe('easings', () => {
  it('match the named curves at sampled points', () => {
    for (const e of [linear, easeIn, easeOut, easeInOut, circIn, circOut, circInOut, backIn, backOut, backInOut, anticipate]) {
      expect(e(0)).toBeCloseTo(0, 5);
      expect(e(1)).toBeCloseTo(1, 3);
    }
    expect(linear(0.3)).toBe(0.3);
    expect(easeIn(0.5)).toBeCloseTo(0.3153, 3);
    expect(easeOut(0.5)).toBeCloseTo(0.6847, 3);
    expect(easeInOut(0.5)).toBeCloseTo(0.5, 5);
    expect(backIn(0.2)).toBeLessThan(0);
    expect(backOut(0.8)).toBeGreaterThan(1);
    expect(circIn(0.5)).toBeCloseTo(1 - Math.sin(Math.acos(0.5)), 6);
    expect(circOut(0.5)).toBeCloseTo(1 - circIn(0.5), 6);
  });

  it('cubicBezier solves x for t', () => {
    const e = cubicBezier(0.25, 0.1, 0.25, 1);
    expect(e(0.5)).toBeCloseTo(0.8024, 3);
    expect(cubicBezier(0.5, 0.5, 0.5, 0.5)(0.37)).toBe(0.37);
  });

  it('mirror and reverse modifiers', () => {
    const mirrored = mirrorEasing(easeIn);
    expect(mirrored(0.25)).toBeCloseTo(easeIn(0.5) / 2, 6);
    expect(mirrored(0.75)).toBeCloseTo(1 - easeIn(0.5) / 2, 6);
    expect(reverseEasing(easeIn)(0.3)).toBeCloseTo(1 - easeIn(0.7), 6);
  });

  it('steps', () => {
    expect(steps(4)(0.3)).toBe(0.25);
    expect(steps(4, 'start')(0.3)).toBe(0.5);
    expect(steps(4)(1)).toBe(0.75);
  });
});

describe('generators', () => {
  it('keyframes with times and per-segment ease', () => {
    const g = keyframes({ keyframes: [0, 100, 0], times: [0, 0.2, 1], duration: 1000, ease: ['linear', 'linear'] });
    expect(g.next(100).value).toBeCloseTo(50, 5);
    expect(g.next(200).value).toBeCloseTo(100, 5);
    expect(g.next(600).value).toBeCloseTo(50, 5);
    expect(g.next(1000)).toEqual({ done: true, value: 0 });
  });

  it('springs settle on the target, overshoot when underdamped and carry velocity', () => {
    const g = spring({ keyframes: [0, 100], stiffness: 100, damping: 10, mass: 1 });
    let max = 0;
    for (let t = 0; t < 3000; t += 10) max = Math.max(max, g.next(t).value);
    expect(max).toBeGreaterThan(100);
    expect(g.next(5000)).toEqual({ done: true, value: 100 });
    const critical = spring({ keyframes: [0, 100], stiffness: 100, damping: 20, mass: 1 });
    let peak = 0;
    for (let t = 0; t < 3000; t += 10) peak = Math.max(peak, critical.next(t).value);
    expect(peak).toBeLessThanOrEqual(100);
    const pushed = spring({ keyframes: [0, 100], stiffness: 100, damping: 10, velocity: 2000 });
    const still = spring({ keyframes: [0, 100], stiffness: 100, damping: 10, velocity: 0 });
    expect(pushed.next(50).value).toBeGreaterThan(still.next(50).value);
  });

  it('duration/bounce springs finish at the duration; visualDuration springs settle near it', () => {
    const g = spring({ keyframes: [0, 1], duration: 500, bounce: 0 });
    expect(g.calculatedDuration).toBe(500);
    expect(g.next(500).value).toBe(1);
    const v = spring({ keyframes: [0, 1], visualDuration: 0.3, bounce: 0.25 });
    expect(Math.abs(v.next(300).value - 1)).toBeLessThan(0.05);
    expect(spring(0.3, 0).toString!()).toMatch(/^\d+ms linear\(0, /);
  });

  it('inertia decays toward power * velocity and springs back from a boundary', () => {
    const g = inertia({ keyframes: [0], velocity: 1000, power: 0.8, timeConstant: 325 });
    expect(g.next(10000).value).toBeCloseTo(800, 0);
    const bounded = inertia({ keyframes: [0], velocity: 1000, max: 100 });
    let last = 0;
    let peak = 0;
    for (let t = 0; t <= 5000; t += 16) {
      last = bounded.next(t).value;
      peak = Math.max(peak, last);
    }
    expect(peak).toBeGreaterThan(100);
    expect(last).toBeCloseTo(100, 0);
    expect(calcGeneratorDuration(bounded)).toBeLessThan(20000);
  });

  it('linear() easing strings for WAAPI', () => {
    expect(generateLinearEasing((p) => p, 30, 10)).toBe('linear(0, 0.5, 1)');
  });
});

describe('mixing values', () => {
  it('numbers, colors in linear RGB and hsl', () => {
    expect(mix(0, 100, 0.25)).toBe(25);
    expect(mixColor('#ff0000', '#0000ff')(0.5)).toBe('rgba(180, 0, 180, 1)');
    expect(mixColor('rgba(0, 0, 0, 0)', 'rgba(255, 255, 255, 1)')(0.5)).toBe('rgba(180, 180, 180, 0.5)');
    expect(mixColor('hsl(0, 100%, 50%)', '#00f')(1)).toBe('rgba(0, 0, 255, 1)');
  });

  it('complex strings keep their template', () => {
    expect(mixComplex('0px 0px 0px rgba(0, 0, 0, 0)', '10px 20px 30px rgba(255, 0, 0, 1)')(0.5)).toBe('5px 10px 15px rgba(180, 0, 0, 0.5)');
    expect(mixComplex('blur(0px) brightness(1)', 'blur(10px) brightness(2)')(0.5)).toBe('blur(5px) brightness(1.5)');
    expect(mix('linear-gradient(0deg, #000 0%, #fff 100%)', 'linear-gradient(90deg, #fff 0%, #000 100%)')(0.5)).toBe(
      'linear-gradient(45deg, rgba(180, 180, 180, 1) 0%, rgba(180, 180, 180, 1) 100%)',
    );
    expect(mix('none', 'block')(0.5)).toBe('block');
  });

  it('interpolate and transform with clamp, ease and descending input', () => {
    const f = interpolate([0, 100], ['#000', '#fff']);
    expect(f(-10)).toBe('rgba(0, 0, 0, 1)');
    expect(interpolate([0, 1], [0, 10], { clamp: false })(2)).toBe(20);
    expect(interpolate([100, 0], [0, 1])(25)).toBe(0.75);
    expect(interpolate([0, 1], [0, 100], { ease: easeIn })(0.5)).toBeCloseTo(31.53, 1);
    expect(transform(50, [0, 100], [0, 1])).toBe(0.5);
    expect(transform([0, 50, 100], [0, 1, 0])(75)).toBe(0.5);
    expect(clamp(0, 1, 2)).toBe(1);
    expect(wrap(0, 10, 12)).toBe(2);
  });
});

describe('styles', () => {
  it('builds transforms in Motion order with units', () => {
    expect(buildTransform({ scale: 2, x: 10, rotate: 45 }, {})).toBe('translateX(10px) scale(2) rotate(45deg)');
    expect(buildTransform({ x: 0, scale: 1 }, {})).toBe('none');
    expect(buildTransform({ x: '50%', transformPerspective: 500, rotateY: 10 }, {})).toBe('perspective(500px) translateX(50%) rotateY(10deg)');
    expect(buildTransform({ x: 10 }, {}, (t, g) => `${g} translateY(${t.x})`)).toBe('translateX(10px) translateY(10px)');
    const st = createRenderState();
    buildHTMLStyles(st, { opacity: 0.5, width: 100, '--size': 4, originX: 0, x: 5 });
    expect(st.style).toEqual({ opacity: 0.5, width: '100px', transform: 'translateX(5px)', transformOrigin: '0% 50% 0' });
    expect(st.vars).toEqual({ '--size': 4 });
  });

  it('SVG attributes and pathLength', () => {
    const st = createRenderState();
    buildSVGAttrs(st, { cx: 10, pathLength: 0.5, pathOffset: 0.25, x: 4 }, false);
    expect(st.attrs).toEqual({ cx: 10, pathLength: 1, strokeDashoffset: '-0.25px', strokeDasharray: '0.5px 1px' });
    expect(st.style.transform).toBe('translateX(4px)');
    expect(st.style.transformBox).toBe('fill-box');
  });
});

describe('MotionValue', () => {
  it('tracks velocity and notifies subscribers', () => {
    const v = motionValue(0);
    const seen: number[] = [];
    v.on('change', (x) => seen.push(x));
    flushFrame(10);
    v.set(10);
    flushFrame(20);
    v.set(20);
    expect(seen).toEqual([10, 20]);
    expect(v.getVelocity()).toBeCloseTo(1000, 5);
    v.jump(5);
    expect(v.getVelocity()).toBe(0);
    expect(v.getPrevious()).toBe(5);
  });

  it('animates with JS, reports isAnimating and stops', async () => {
    const v = motionValue(0);
    const onStart = vi.fn();
    const onComplete = vi.fn();
    v.on('animationStart', onStart);
    v.on('animationComplete', onComplete);
    const controls = animate(v, 100, { duration: 1, ease: 'linear' });
    expect(v.isAnimating()).toBe(true);
    expect(onStart).toHaveBeenCalled();
    advance(500);
    expect(v.get()).toBeGreaterThan(40);
    expect(v.get()).toBeLessThan(60);
    advance(600);
    await controls;
    expect(v.get()).toBe(100);
    await flushMicrotasks();
    expect(onComplete).toHaveBeenCalled();
    expect(v.isAnimating()).toBe(false);
  });

  it('playback controls: pause, play, time, speed, complete, cancel', () => {
    const v = motionValue(0);
    const a = animate(v, 100, { duration: 1, ease: 'linear' });
    advance(250);
    a.pause();
    const paused = v.get();
    advance(250);
    expect(v.get()).toBeCloseTo(paused, 5);
    a.time = 0.5;
    advance(17);
    expect(v.get()).toBeCloseTo(50, 0);
    a.play();
    a.speed = 2;
    expect(a.speed).toBe(2);
    a.complete();
    advance(17);
    expect(v.get()).toBe(100);
    const b = animate(v, 0, { duration: 1 });
    advance(100);
    b.cancel();
    expect(v.get()).toBe(100);
    expect(a.duration).toBe(1);
  });

  it('keeps the velocity of an interrupted spring', () => {
    const v = motionValue(0);
    animate(v, 100, { type: 'spring', stiffness: 200, damping: 20 });
    advance(100);
    const velocity = v.getVelocity();
    expect(velocity).toBeGreaterThan(0);
    animate(v, 0, { type: 'spring', stiffness: 200, damping: 20 });
    const before = v.get();
    advance(17);
    expect(v.get()).toBeGreaterThan(before - 1);
  });

  it('repeat, repeatType and repeatDelay', () => {
    const v = motionValue(0);
    animate(v, [0, 100], { duration: 0.1, ease: 'linear', repeat: 1, repeatType: 'reverse' });
    advance(100);
    expect(v.get()).toBeCloseTo(100, -1);
    advance(110);
    expect(v.get()).toBe(0);
  });

  it('null keyframe wildcards and type: false', () => {
    const v = motionValue(20);
    animate(v, [null, 50, 100], { duration: 0.2, ease: 'linear' });
    advance(50);
    expect(v.get()).toBeCloseTo(35, 0);
    animate(v, 7, { type: false });
    advance(17);
    expect(v.get()).toBe(7);
  });

  it('derived values: transform, spring, velocity, template', () => {
    const x = motionValue(0);
    const opacity = transformMotionValue(x, [0, 100], [1, 0]);
    const doubled = transformMotionValue(() => x.get() * 2);
    const combined = transformMotionValue([x, opacity], ([a, b]: number[]) => a + b);
    const tpl = motionTemplate`translateX(${x}px)`;
    x.set(50);
    advance(17);
    expect(opacity.get()).toBe(0.5);
    expect(doubled.get()).toBe(100);
    expect(combined.get()).toBe(50.5);
    expect(tpl.get()).toBe('translateX(50px)');
    const sp = springMotionValue(x, { stiffness: 300, damping: 30 });
    x.set(100);
    advance(34);
    expect(sp.get()).toBeGreaterThan(50);
    expect(sp.get()).toBeLessThan(100);
    advance(2000);
    expect(sp.get()).toBeCloseTo(100, 1);
    const vel = velocityMotionValue(x);
    x.set(110);
    advance(17);
    expect(vel.get()).not.toBe(0);
  });
});

describe('frame loop', () => {
  it('runs steps in order and cancels', () => {
    const order: string[] = [];
    frame.render(() => order.push('render'));
    frame.read(() => order.push('read'));
    frame.update(() => order.push('update'));
    const cancelled = frame.postRender(() => order.push('nope'));
    cancelFrame(cancelled);
    flushFrame(16);
    expect(order).toEqual(['read', 'update', 'render']);
  });
});

describe('stagger', () => {
  it('from first, last, center and with ease', () => {
    expect([0, 1, 2].map((i) => stagger(0.1)(i, 3))).toEqual([0, 0.1, 0.2]);
    expect(stagger(0.1, { from: 'last' })(0, 3)).toBeCloseTo(0.2, 6);
    expect(stagger(0.1, { from: 'center' })(0, 3)).toBeCloseTo(0.1, 6);
    expect(stagger(0.1, { startDelay: 1 })(1, 3)).toBeCloseTo(1.1, 6);
    expect(stagger(0.1, { ease: 'easeIn' })(1, 3)).toBeLessThan(0.1);
  });
});

describe('utilities', () => {
  it('distance, distance2D and pipe', () => {
    expect(distance(-2, 3)).toBe(5);
    expect(distance2D({ x: 0, y: 0 }, { x: 3, y: 4 })).toBe(5);
    expect(pipe((v: number) => v + 1, (v: number) => v * 2)(1)).toBe(4);
  });

  it('delay calls back on the frame loop after the timeout, once, and can be cancelled', () => {
    const calls: number[] = [];
    delay((overshoot) => calls.push(overshoot), 100);
    const cancel = delay(() => calls.push(-1), 100);
    cancel();
    advance(50);
    expect(calls).toEqual([]);
    advance(100);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toBeGreaterThanOrEqual(0);
    advance(200);
    expect(calls).toHaveLength(1);
  });
});
