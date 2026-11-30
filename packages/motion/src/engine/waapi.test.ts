import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushFrame } from './frameloop.js';
import { __kmRef, flushMotionMounts } from './krate.js';
import { animate, createAnimationsFromSequence } from './animate.js';
import { motionValue } from './motion-value.js';

// Opacity, transform, filter and clip-path run on the browser's animation
// engine when the transition allows it; springs become a linear() easing.

interface Call {
  keyframes: Record<string, unknown>;
  options: KeyframeAnimationOptions;
  anim: { onfinish: null | (() => void); cancel: () => void; playState: string; currentTime: number; playbackRate: number; effect: { getComputedTiming: () => { duration: number } } };
}

const calls: Call[] = [];
(Element.prototype as any).animate = function (keyframes: Record<string, unknown>, options: KeyframeAnimationOptions) {
  const anim = { onfinish: null, cancel: vi.fn(), playState: 'running', currentTime: 0, playbackRate: 1, effect: { getComputedTiming: () => ({ duration: Number(options?.duration) }) }, pause() {}, play() {}, finish() {} };
  calls.push({ keyframes, options, anim: anim as any });
  return anim;
};

afterEach(() => {
  calls.length = 0;
  document.body.innerHTML = '';
});

describe('Web Animations', () => {
  it('runs opacity on WAAPI with a cubic-bezier, and commits the final value on finish', async () => {
    const el = document.createElement('div');
    document.body.appendChild(el);
    __kmRef(() => ({ initial: { opacity: 0 }, animate: { opacity: 1 }, transition: { duration: 0.5, ease: [0.4, 0, 0.2, 1] } }), undefined, undefined, 'div')(el);
    flushMotionMounts();
    flushFrame(16);
    const call = calls.find((c) => 'opacity' in c.keyframes)!;
    expect(call).toBeDefined();
    expect(call.keyframes.opacity).toEqual([0, 1]);
    expect(call.options).toMatchObject({ duration: 500, easing: 'cubic-bezier(0.4, 0, 0.2, 1)', fill: 'both', iterations: 1 });
    call.anim.onfinish!();
    expect(el.style.opacity).toBe('1');
  });

  it('turns a spring into a linear() easing for WAAPI', () => {
    const el = document.createElement('div');
    document.body.appendChild(el);
    __kmRef(() => ({ animate: { opacity: 0.5 }, transition: { type: 'spring', bounce: 0.4, duration: 0.6 } }), undefined, undefined, 'div')(el);
    flushMotionMounts();
    flushFrame(32);
    const call = calls.find((c) => 'opacity' in c.keyframes)!;
    expect(String(call.options.easing)).toMatch(/^linear\(0, /);
  });

  it('keeps individual transforms, onUpdate and mirror repeats on the JS loop', () => {
    const el = document.createElement('div');
    document.body.appendChild(el);
    __kmRef(() => ({ animate: { x: 100, opacity: 0.5 }, transition: { duration: 0.2, repeat: 1, repeatType: 'mirror' } }), undefined, undefined, 'div')(el);
    flushMotionMounts();
    flushFrame(48);
    expect(calls).toHaveLength(0);
  });
});

describe('timelines', () => {
  it('lays out segments with at, labels and keyframe offsets', () => {
    const a = motionValue(0);
    const b = motionValue(0);
    const defs = createAnimationsFromSequence([
      [a, 100, { duration: 1 }],
      'mid',
      [b, 50, { duration: 0.5, at: '-0.5' }],
      [a, 0, { duration: 1, at: 'mid' }],
    ]);
    const da = defs.get(a)!;
    expect(da.transition.default.duration).toBe(2);
    expect(da.keyframes.default).toEqual([null, 100, null, 0]);
    expect(da.transition.default.times).toEqual([0, 0.5, 0.5, 1]);
    const db = defs.get(b)!;
    expect(db.transition.default.times).toEqual([0, 0.25, 0.5, 1]);
  });

  it('plays a sequence on motion values', () => {
    const a = motionValue(0);
    const controls = animate([[a, 100, { duration: 0.1, ease: 'linear' }]]);
    expect(controls.duration).toBeCloseTo(0.1, 5);
    controls.stop();
  });
});
