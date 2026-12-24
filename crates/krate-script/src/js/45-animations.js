// Web Animations. This keeps what a script sees of an animation; what is drawn
// is made by the document from the keyframes, the timing and either the time
// the animation holds at or when it started (`blitz_dom::script_animation`).
// `n.anim(read, numbers, strings)` is its door; `read` brings styles up to date
// first.

const kAnimation = Symbol('animation');
const kEffect = Symbol('effect');
// Not idle, in the order they were made.
const liveAnimations = new Set();
const pendingAnimations = new Set();
let animationSequence = 0;

const timelineTime = () => n.anim(0, [], ['time'])[0];

class AnimationTimeline {
  get duration() {
    return null;
  }
}
class DocumentTimeline extends AnimationTimeline {
  constructor(options) {
    super();
    this._origin = Number((options && options.originTime) || 0);
  }
  get currentTime() {
    return timelineTime() - this._origin;
  }
}
const documentTimeline = new DocumentTimeline();

class AnimationPlaybackEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._currentTime = init && init.currentTime !== undefined ? init.currentTime : null;
    this._timelineTime = init && init.timelineTime !== undefined ? init.timelineTime : null;
  }
  get currentTime() {
    return this._currentTime;
  }
  get timelineTime() {
    return this._timelineTime;
  }
}

// Keyframes.

const cssName = (key) => {
  if (key.startsWith('--')) return key;
  if (key === 'cssFloat') return 'float';
  if (key === 'cssOffset') return 'offset';
  if (key.indexOf('-') >= 0) return null;
  const name = key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  return /^(webkit|moz|ms)-/.test(name) ? '-' + name : name;
};

const composites = ['replace', 'add', 'accumulate'];

const checkedEasing = (value) => {
  const text = String(value);
  if (n.anim(0, [], ['easing', text])[0] !== 1) throw new TypeError(`'${text}' is not a valid value for easing`);
  return text;
};

const checkedComposite = (value, auto) => {
  if (value === undefined || value === null) return auto ? 'auto' : 'replace';
  const text = String(value);
  if (composites.indexOf(text) < 0 && !(auto && text === 'auto')) {
    throw new TypeError(`'${text}' is not a valid value for composite`);
  }
  return text;
};

const checkedOffset = (value) => {
  if (value === null || value === undefined) return null;
  const offset = Number(value);
  if (!(offset >= 0 && offset <= 1)) throw new TypeError('Offsets must be null or in the range [0,1].');
  return offset;
};

const isProperty = (key) => key !== 'offset' && key !== 'easing' && key !== 'composite' && cssName(key) !== null;

const spread = (count, i) => (count === 1 ? 1 : i / (count - 1));

function normalizeKeyframes(input) {
  if (input === null || input === undefined) return [];
  if (typeof input !== 'object') throw new TypeError('Keyframes must be null or an object');
  const frames = [];
  if (typeof input[Symbol.iterator] === 'function') {
    for (const given of input) {
      if (given !== null && given !== undefined && typeof given !== 'object') {
        throw new TypeError('Keyframes must be objects');
      }
      const from = given || {};
      const values = [];
      for (const key in from) {
        if (isProperty(key) && from[key] !== undefined) values.push([key, String(from[key])]);
      }
      frames.push({
        offset: checkedOffset(from.offset),
        easing: from.easing === undefined ? 'linear' : checkedEasing(from.easing),
        composite: checkedComposite(from.composite, true),
        values,
      });
    }
  } else {
    // An object of lists: each property is spread over the whole on its own.
    const at = new Map();
    for (const key in input) {
      if (!isProperty(key) || input[key] === undefined) continue;
      const list = Array.isArray(input[key]) ? input[key] : [input[key]];
      for (let i = 0; i < list.length; i++) {
        const offset = spread(list.length, i);
        let frame = at.get(offset);
        if (frame === undefined) at.set(offset, (frame = []));
        frame.push([key, String(list[i])]);
      }
    }
    for (const offset of [...at.keys()].sort((a, b) => a - b)) {
      frames.push({ offset: null, computedOffset: offset, easing: 'linear', composite: 'auto', values: at.get(offset) });
    }
    const list = (value) => (value === undefined ? [] : Array.isArray(value) ? value : [value]);
    const offsets = list(input.offset).map(checkedOffset);
    const easings = list(input.easing).map(checkedEasing);
    const made = list(input.composite).map((c) => checkedComposite(c, true));
    frames.forEach((frame, i) => {
      if (i < offsets.length) frame.offset = offsets[i];
      if (easings.length > 0) frame.easing = easings[i % easings.length];
      if (made.length > 0) frame.composite = made[i % made.length];
    });
  }
  let last = 0;
  for (const frame of frames) {
    if (frame.offset === null) continue;
    if (frame.offset < last) throw new TypeError('Offsets must be monotonically non-decreasing.');
    last = frame.offset;
  }
  computeOffsets(frames);
  return frames;
}

function computeOffsets(frames) {
  const count = frames.length;
  if (count === 0) return;
  const known = frames.map((f) => (f.offset !== null ? f.offset : f.computedOffset === undefined ? null : f.computedOffset));
  if (known[count - 1] === null) known[count - 1] = 1;
  if (count > 1 && known[0] === null) known[0] = 0;
  let from = 0;
  for (let i = 1; i < count; i++) {
    if (known[i] === null) continue;
    for (let j = from + 1; j < i; j++) known[j] = known[from] + ((known[i] - known[from]) * (j - from)) / (i - from);
    from = i;
  }
  frames.forEach((frame, i) => {
    frame.computedOffset = known[i];
  });
}

// Timing.

const fills = ['none', 'forwards', 'backwards', 'both', 'auto'];
const directions = ['normal', 'reverse', 'alternate', 'alternate-reverse'];

const defaultTiming = () => ({
  delay: 0,
  direction: 'normal',
  duration: 'auto',
  easing: 'linear',
  endDelay: 0,
  fill: 'auto',
  iterationStart: 0,
  iterations: 1,
});

function applyTiming(timing, given) {
  const out = Object.assign({}, timing);
  const number = (name, min) => {
    if (given[name] === undefined) return;
    const value = Number(given[name]);
    if (Number.isNaN(value) || (min === undefined ? !Number.isFinite(value) : value < min)) {
      throw new TypeError(`Invalid value for ${name}`);
    }
    out[name] = value;
  };
  number('delay');
  number('endDelay');
  number('iterationStart', 0);
  number('iterations', 0);
  if (out.iterationStart === Infinity) throw new TypeError('Invalid value for iterationStart');
  if (given.duration !== undefined) {
    if (given.duration === 'auto') out.duration = 'auto';
    else if (typeof given.duration === 'number' && given.duration >= 0) out.duration = given.duration;
    else throw new TypeError('duration must be non-negative or auto');
  }
  for (const [name, allowed] of [['fill', fills], ['direction', directions]]) {
    if (given[name] === undefined) continue;
    if (allowed.indexOf(String(given[name])) < 0) throw new TypeError(`'${given[name]}' is not a valid value for ${name}`);
    out[name] = String(given[name]);
  }
  if (given.easing !== undefined) out.easing = checkedEasing(given.easing);
  return out;
}

const activeDuration = (t) => {
  const duration = t.duration === 'auto' ? 0 : t.duration;
  return duration === 0 || t.iterations === 0 ? 0 : duration * t.iterations;
};
const endTime = (t) => Math.max(t.delay + activeDuration(t) + t.endDelay, 0);
const fillsForwards = (t) => t.fill === 'forwards' || t.fill === 'both';

const timingNumbers = (t) => [
  t.delay,
  t.endDelay,
  t.duration === 'auto' ? 0 : t.duration,
  t.iterations,
  t.iterationStart,
  directions.indexOf(t.direction),
  (t.fill === 'backwards' || t.fill === 'both' ? 1 : 0) + (fillsForwards(t) ? 2 : 0),
];

// Effects.

class AnimationEffect {
  getTiming() {
    return Object.assign({}, this[kEffect].timing);
  }
  getComputedTiming() {
    const e = this[kEffect];
    const t = e.timing;
    const animation = e.animation;
    const local = animation === null ? null : animation.currentTime;
    let found = [];
    if (local !== null) {
      const rate = animation.playbackRate;
      found = n.anim(0, timingNumbers(t).concat([local, rate]), ['progress', t.easing]);
    }
    return Object.assign({}, t, {
      duration: t.duration === 'auto' ? 0 : t.duration,
      fill: t.fill === 'auto' ? 'none' : t.fill,
      activeDuration: activeDuration(t),
      endTime: endTime(t),
      localTime: local,
      progress: found.length === 0 ? null : found[0],
      currentIteration: found.length === 0 ? null : found[1],
    });
  }
  updateTiming(timing) {
    const e = this[kEffect];
    e.timing = applyTiming(e.timing, timing || {});
    effectChanged(this);
  }
}

class KeyframeEffect extends AnimationEffect {
  constructor(target, keyframes, options) {
    super();
    if (target instanceof KeyframeEffect) {
      const from = target[kEffect];
      this[kEffect] = Object.assign({}, from, { timing: Object.assign({}, from.timing), animation: null });
      return;
    }
    const given = typeof options === 'number' ? { duration: options } : options || {};
    this[kEffect] = {
      target: target || null,
      pseudo: given.pseudoElement || null,
      composite: checkedComposite(given.composite, false),
      iterationComposite: given.iterationComposite === 'accumulate' ? 'accumulate' : 'replace',
      frames: normalizeKeyframes(keyframes),
      timing: applyTiming(defaultTiming(), given),
      animation: null,
    };
  }
  get target() {
    return this[kEffect].target;
  }
  set target(value) {
    const e = this[kEffect];
    if (e.animation !== null) dropEffect(e.animation);
    e.target = value || null;
    effectChanged(this);
  }
  get pseudoElement() {
    return this[kEffect].pseudo;
  }
  get composite() {
    return this[kEffect].composite;
  }
  set composite(value) {
    this[kEffect].composite = checkedComposite(value, false);
    effectChanged(this);
  }
  get iterationComposite() {
    return this[kEffect].iterationComposite;
  }
  getKeyframes() {
    return this[kEffect].frames.map((frame) => {
      const out = {
        offset: frame.offset,
        computedOffset: frame.computedOffset,
        easing: frame.easing,
        composite: frame.composite,
      };
      for (const [key, value] of frame.values) out[key] = value;
      return out;
    });
  }
  setKeyframes(keyframes) {
    this[kEffect].frames = normalizeKeyframes(keyframes);
    effectChanged(this);
  }
}

function effectChanged(effect) {
  const animation = effect[kEffect].animation;
  if (animation === null) return;
  animation[kAnimation].sent = false;
  updateFinished(animation, false);
}

// What the document draws.

function dropEffect(animation) {
  const s = animation[kAnimation];
  if (!s.sent) return;
  s.sent = false;
  n.anim(0, [s.id], ['drop']);
}

const orNaN = (value) => (value === null ? NaN : value);

function push(animation) {
  const s = animation[kAnimation];
  const e = s.effect === null ? null : s.effect[kEffect];
  const target = e === null ? null : e.target;
  const state = playStateOf(animation);
  if (
    target === null ||
    target[kId] === undefined ||
    e.pseudo !== null ||
    state === 'idle' ||
    s.replaceState === 'removed' ||
    (state === 'finished' && !s.pending && !fillsForwards(e.timing))
  ) {
    dropEffect(animation);
    return;
  }
  const held = s.hold !== null;
  const origin = s.timeline === null ? 0 : s.timeline._origin;
  const where = [orNaN(s.hold), held || s.start === null ? NaN : s.start + origin, s.rate];
  if (s.sent) {
    n.anim(0, [s.id].concat(where), ['state']);
    return;
  }
  s.sent = true;
  const numbers = [s.id, target[kId]]
    .concat(timingNumbers(e.timing), [composites.indexOf(e.composite)], where, [e.frames.length]);
  const strings = ['effect', e.timing.easing];
  for (const frame of e.frames) {
    const values = [];
    for (const [key, value] of frame.values) values.push(cssName(key), value);
    numbers.push(frame.computedOffset, composites.indexOf(frame.composite), values.length / 2);
    strings.push(frame.easing, ...values);
  }
  n.anim(0, numbers, strings);
}

// Animations.

const deferred = () => {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject, settled: false };
};

const settle = (d, value) => {
  d.settled = true;
  d.resolve(value);
};

const effectEnd = (s) => (s.effect === null ? 0 : endTime(s.effect[kEffect].timing));

const now = (s) => (s.timeline === null ? null : s.timeline.currentTime);

// From the start time alone, whatever is held.
const unconstrained = (s) => {
  const time = now(s);
  return time === null || s.start === null ? null : (time - s.start) * s.rate;
};

const currentTimeOf = (s) => (s.hold !== null ? s.hold : unconstrained(s));

function playStateOf(animation) {
  const s = animation[kAnimation];
  const current = currentTimeOf(s);
  if (current === null && s.start === null && s.pending === null) return 'idle';
  if (s.pending === 'pause' || (s.start === null && s.pending !== 'play')) return 'paused';
  if (current !== null && ((s.rate > 0 && current >= effectEnd(s)) || (s.rate < 0 && current <= 0))) return 'finished';
  return 'running';
}

const applyPendingRate = (s) => {
  if (s.pendingRate === null) return;
  s.rate = s.pendingRate;
  s.pendingRate = null;
};

function schedule(animation) {
  const s = animation[kAnimation];
  pendingAnimations.add(animation);
  if (s.ready.settled) s.ready = deferred();
  n.requestFrame();
}

// A frame starts what was asked to play or pause.
function startAnimations() {
  if (pendingAnimations.size === 0) return;
  const all = [...pendingAnimations];
  pendingAnimations.clear();
  for (const animation of all) {
    const s = animation[kAnimation];
    const time = now(s);
    if (s.pending === null || time === null) continue;
    if (s.pending === 'play') {
      if (s.hold !== null) {
        applyPendingRate(s);
        s.start = time - (s.rate === 0 ? s.hold : s.hold / s.rate);
        if (s.rate !== 0) s.hold = null;
      } else if (s.start !== null && s.pendingRate !== null) {
        const current = (time - s.start) * s.rate;
        applyPendingRate(s);
        if (s.rate === 0) s.hold = current;
        s.start = s.rate === 0 ? time : time - current / s.rate;
      }
    } else {
      if (s.start !== null && s.hold === null) s.hold = (time - s.start) * s.rate;
      applyPendingRate(s);
      s.start = null;
    }
    s.pending = null;
    settle(s.ready, animation);
    updateFinished(animation, false);
  }
}

function arm(animation) {
  const s = animation[kAnimation];
  if (s.timer !== 0) clearTimeout(s.timer);
  s.timer = 0;
  if (s.pending !== null || s.start === null || s.hold !== null || s.rate === 0) return;
  const end = effectEnd(s);
  if (s.rate > 0 && end === Infinity) return;
  const current = (performance.now() - s.timeline._origin - s.start) * s.rate;
  const left = s.rate > 0 ? (end - current) / s.rate : current / -s.rate;
  s.timer = setTimeout(() => {
    s.timer = 0;
    // The timeline moves with the pictures. When none come any more, the end
    // is reached all the same.
    const late = (performance.now() - s.timeline._origin - s.start) * s.rate;
    if (s.rate > 0 ? late >= end + 100 : late <= -100) {
      s.hold = s.rate > 0 ? end : 0;
      updateFinished(animation, true);
    } else {
      updateFinished(animation, false);
    }
  }, Math.max(left, 4));
}

function fire(animation, type, currentTime) {
  const s = animation[kAnimation];
  const timelineNow = now(s);
  queueTask(() => {
    const event = new AnimationPlaybackEvent(type, { currentTime, timelineTime: timelineNow });
    const handler = animation['on' + type];
    if (typeof handler === 'function') handler.call(animation, event);
    animation.dispatchEvent(event);
  });
}

// The "update an animation's finished state" steps.
function updateFinished(animation, seeked) {
  const s = animation[kAnimation];
  const free = seeked ? currentTimeOf(s) : unconstrained(s);
  if (free !== null && s.start !== null && s.pending === null) {
    const end = effectEnd(s);
    if (s.rate > 0 && free >= end) {
      s.hold = seeked ? free : s.previous === null ? end : Math.max(s.previous, end);
    } else if (s.rate < 0 && free <= 0) {
      s.hold = seeked ? free : s.previous === null ? 0 : Math.min(s.previous, 0);
    } else if (s.rate !== 0) {
      if (seeked && s.hold !== null) s.start = now(s) - s.hold / s.rate;
      s.hold = null;
    }
  }
  s.previous = currentTimeOf(s);
  if (playStateOf(animation) === 'finished') {
    if (s.pending === null && !s.finished.settled && !s.finishing) {
      s.finishing = true;
      queueMicrotask(() => {
        s.finishing = false;
        if (s.finished.settled || playStateOf(animation) !== 'finished' || s.pending !== null) return;
        settle(s.finished, animation);
        fire(animation, 'finish', animation.currentTime);
        removeReplaced(animation);
      });
    }
  } else if (s.finished.settled) {
    s.finished = deferred();
  }
  arm(animation);
  push(animation);
}

const propertiesOf = (s) => {
  const out = new Set();
  for (const frame of s.effect[kEffect].frames) for (const [key] of frame.values) out.add(cssName(key));
  return out;
};

const filling = (animation) => {
  const s = animation[kAnimation];
  return (
    s.effect !== null &&
    s.effect[kEffect].target !== null &&
    s.replaceState === 'active' &&
    playStateOf(animation) === 'finished' &&
    fillsForwards(s.effect[kEffect].timing)
  );
};

// A filling animation that later ones cover wholly is removed.
function removeReplaced(finished) {
  if (!filling(finished)) return;
  const target = finished[kAnimation].effect[kEffect].target;
  const covered = new Set();
  const found = [...liveAnimations]
    .filter((a) => filling(a) && a[kAnimation].effect[kEffect].target === target)
    .sort((a, b) => b[kAnimation].id - a[kAnimation].id);
  for (const animation of found) {
    const s = animation[kAnimation];
    const properties = [...propertiesOf(s)];
    if (properties.length > 0 && properties.every((p) => covered.has(p))) {
      s.replaceState = 'removed';
      dropEffect(animation);
      liveAnimations.delete(animation);
      fire(animation, 'remove', animation.currentTime);
    } else if (s.effect[kEffect].composite === 'replace') {
      for (const p of properties) covered.add(p);
    }
  }
}

class Animation extends EventTarget {
  constructor(effect, timeline) {
    super();
    this[kAnimation] = {
      id: ++animationSequence,
      effect: null,
      timeline: timeline === undefined ? documentTimeline : timeline,
      start: null,
      hold: null,
      rate: 1,
      pendingRate: null,
      pending: null,
      previous: null,
      finishing: false,
      finished: deferred(),
      ready: deferred(),
      timer: 0,
      replaceState: 'active',
      sent: false,
      name: '',
    };
    settle(this[kAnimation].ready, this);
    this.onfinish = null;
    this.oncancel = null;
    this.onremove = null;
    if (effect) this.effect = effect;
  }
  get id() {
    return this[kAnimation].name;
  }
  set id(value) {
    this[kAnimation].name = String(value);
  }
  get effect() {
    return this[kAnimation].effect;
  }
  set effect(value) {
    const s = this[kAnimation];
    if (s.effect === value) return;
    dropEffect(this);
    if (s.effect !== null) s.effect[kEffect].animation = null;
    if (value) {
      const other = value[kEffect].animation;
      if (other !== null) other.effect = null;
      value[kEffect].animation = this;
    }
    s.effect = value || null;
    updateFinished(this, false);
  }
  get timeline() {
    return this[kAnimation].timeline;
  }
  get playState() {
    return playStateOf(this);
  }
  get pending() {
    return this[kAnimation].pending !== null;
  }
  get replaceState() {
    return this[kAnimation].replaceState;
  }
  get ready() {
    return this[kAnimation].ready.promise;
  }
  get finished() {
    return this[kAnimation].finished.promise;
  }
  get playbackRate() {
    return this[kAnimation].rate;
  }
  set playbackRate(value) {
    const s = this[kAnimation];
    const rate = Number(value);
    const current = currentTimeOf(s);
    s.pendingRate = null;
    s.rate = rate;
    if (current !== null) this.currentTime = current;
    else updateFinished(this, false);
  }
  get currentTime() {
    return currentTimeOf(this[kAnimation]);
  }
  set currentTime(value) {
    const s = this[kAnimation];
    if (value === null || value === undefined) {
      if (currentTimeOf(s) !== null) throw new TypeError('currentTime may not be changed from resolved to unresolved');
      return;
    }
    const time = Number(value);
    if (s.hold !== null || s.start === null || s.timeline === null || s.rate === 0) s.hold = time;
    else s.start = now(s) - time / s.rate;
    if (s.timeline === null) s.start = null;
    s.previous = null;
    if (s.pending === 'pause') {
      s.hold = time;
      applyPendingRate(s);
      s.start = null;
      s.pending = null;
      pendingAnimations.delete(this);
      settle(s.ready, this);
    }
    liveAnimations.add(this);
    updateFinished(this, true);
  }
  get startTime() {
    return this[kAnimation].start;
  }
  set startTime(value) {
    const s = this[kAnimation];
    const time = value === null || value === undefined ? null : Number(value);
    if (s.timeline === null && time !== null) s.hold = null;
    const previous = currentTimeOf(s);
    applyPendingRate(s);
    s.start = time;
    if (time !== null) {
      if (s.rate !== 0) s.hold = null;
    } else {
      s.hold = previous;
    }
    if (s.pending !== null) {
      s.pending = null;
      pendingAnimations.delete(this);
      settle(s.ready, this);
    }
    if (time !== null || s.hold !== null) liveAnimations.add(this);
    updateFinished(this, true);
  }
  play() {
    const s = this[kAnimation];
    const current = currentTimeOf(s);
    const rate = s.pendingRate === null ? s.rate : s.pendingRate;
    const end = effectEnd(s);
    let seek = null;
    if (rate > 0 && (current === null || current < 0 || current >= end)) seek = 0;
    else if (rate < 0 && (current === null || current <= 0 || current > end)) {
      if (end === Infinity) throw domError('InvalidStateError', 'Cannot play reversed an infinite animation');
      seek = end;
    } else if (rate === 0 && current === null) seek = 0;
    if (seek !== null) s.hold = seek;
    if (s.hold !== null) s.start = null;
    liveAnimations.add(this);
    if (s.hold === null && s.pending !== 'pause' && s.pendingRate === null) return;
    s.pending = 'play';
    s.previous = null;
    schedule(this);
    updateFinished(this, false);
  }
  pause() {
    const s = this[kAnimation];
    if (s.pending === 'pause' || playStateOf(this) === 'paused') return;
    if (currentTimeOf(s) === null) {
      const end = effectEnd(s);
      if (s.rate < 0 && end === Infinity) throw domError('InvalidStateError', 'Cannot pause an infinite animation played backwards');
      s.hold = s.rate >= 0 ? 0 : end;
    }
    liveAnimations.add(this);
    s.pending = 'pause';
    schedule(this);
    updateFinished(this, false);
  }
  finish() {
    const s = this[kAnimation];
    const rate = s.pendingRate === null ? s.rate : s.pendingRate;
    const end = effectEnd(s);
    if (rate === 0 || (rate > 0 && end === Infinity)) {
      throw domError('InvalidStateError', 'Cannot finish an animation with no end time');
    }
    applyPendingRate(s);
    const limit = s.rate > 0 ? end : 0;
    const time = now(s);
    if (time !== null) s.start = time - limit / s.rate;
    s.hold = limit;
    if (s.pending !== null) {
      s.pending = null;
      pendingAnimations.delete(this);
      settle(s.ready, this);
    }
    s.previous = null;
    liveAnimations.add(this);
    updateFinished(this, true);
  }
  cancel() {
    const s = this[kAnimation];
    if (playStateOf(this) !== 'idle') {
      if (s.pending !== null) {
        s.pending = null;
        pendingAnimations.delete(this);
        applyPendingRate(s);
        s.ready.promise.catch(() => {});
        s.ready.reject(domError('AbortError', 'The user aborted a request.'));
        s.ready = deferred();
        settle(s.ready, this);
      }
      if (!s.finished.settled) {
        s.finished.promise.catch(() => {});
        s.finished.reject(domError('AbortError', 'The user aborted a request.'));
      }
      s.finished = deferred();
      fire(this, 'cancel', null);
    }
    s.hold = null;
    s.start = null;
    s.previous = null;
    if (s.timer !== 0) clearTimeout(s.timer);
    s.timer = 0;
    liveAnimations.delete(this);
    dropEffect(this);
  }
  reverse() {
    const s = this[kAnimation];
    if (s.timeline === null) throw domError('InvalidStateError', 'Cannot reverse an animation without a timeline');
    const before = s.pendingRate;
    s.pendingRate = -(s.pendingRate === null ? s.rate : s.pendingRate);
    try {
      this.play();
    } catch (e) {
      s.pendingRate = before;
      throw e;
    }
  }
  updatePlaybackRate(value) {
    const s = this[kAnimation];
    const rate = Number(value);
    const state = playStateOf(this);
    s.pendingRate = rate;
    if (s.pending !== null) return;
    if (state === 'idle' || state === 'paused') {
      applyPendingRate(s);
      push(this);
    } else if (state === 'finished') {
      const current = unconstrained(s);
      s.start = rate === 0 ? now(s) : now(s) - current / rate;
      applyPendingRate(s);
      updateFinished(this, false);
    } else {
      this.play();
    }
  }
  persist() {
    this[kAnimation].replaceState = 'persisted';
  }
  commitStyles() {
    const s = this[kAnimation];
    const target = s.effect === null ? null : s.effect[kEffect].target;
    if (target === null || target.style === undefined) {
      throw domError('NoModificationAllowedError', 'The target has no style attribute');
    }
    if (!s.sent) return;
    const id = s.id;
    const found = n.anim(1, [id], ['commit']);
    for (let i = 0; i + 1 < found.length; i += 2) target.style.setProperty(found[i], found[i + 1]);
  }
}

// Those that show something now or are still to: in their active time, before
// it and played forwards or filled, or past it and played backwards or filled.
const relevant = (animation) => {
  const s = animation[kAnimation];
  if (s.effect === null || s.replaceState === 'removed' || playStateOf(animation) === 'idle') return false;
  const local = currentTimeOf(s);
  if (local === null) return true;
  const t = s.effect[kEffect].timing;
  const end = endTime(t);
  const from = Math.max(Math.min(t.delay, end), 0);
  const to = Math.max(Math.min(t.delay + activeDuration(t), end), 0);
  if (local < from || (s.rate < 0 && local === from)) {
    return s.rate > 0 || t.fill === 'backwards' || t.fill === 'both';
  }
  if (local > to || (s.rate >= 0 && local === to)) return s.rate < 0 || fillsForwards(t);
  return true;
};

// CSS animations and transitions, which the document runs.

const cssAnimations = new Map();

class CSSAnimation extends Animation {
  get playState() {
    const row = cssRow(this);
    return row === null ? 'finished' : row.paused ? 'paused' : 'running';
  }
  get pending() {
    return false;
  }
  get currentTime() {
    const row = cssRow(this);
    return row === null ? null : row.current;
  }
  set currentTime(value) {
    if (value !== null && value !== undefined) cssDo(this, 4, Number(value));
  }
  get startTime() {
    const row = cssRow(this);
    return row === null ? null : timelineTime() - row.current;
  }
  set startTime(value) {}
  get finished() {
    const s = this[kAnimation];
    const wait = () => {
      const row = cssRow(this);
      if (row === null) return settle(s.finished, this);
      const end = row.delay + row.duration * row.iterations;
      if (end !== Infinity) setTimeout(wait, Math.max(end - row.current, 16));
    };
    if (!s.finished.settled && !s.finishing) {
      s.finishing = true;
      wait();
    }
    return s.finished.promise;
  }
  get effect() {
    const animation = this;
    const info = this._css;
    const timing = () => ({
      delay: info.delay,
      direction: 'normal',
      duration: info.duration,
      easing: 'linear',
      endDelay: 0,
      fill: info.transition ? 'backwards' : 'none',
      iterationStart: 0,
      iterations: info.iterations,
    });
    return {
      target: info.target,
      pseudoElement: null,
      getTiming: timing,
      getComputedTiming: () => {
        const t = timing();
        return Object.assign(t, {
          activeDuration: activeDuration(t),
          endTime: endTime(t),
          localTime: animation.currentTime,
        });
      },
      getKeyframes: () => [],
      updateTiming: () => {},
    };
  }
  set effect(value) {}
  play() {
    cssDo(this, 3, 0);
  }
  pause() {
    cssDo(this, 2, 0);
  }
  finish() {
    endCss(this, 0);
  }
  cancel() {
    endCss(this, 1);
  }
  commitStyles() {}
}
class CSSTransition extends CSSAnimation {
  get transitionProperty() {
    return this._css.name;
  }
}
Object.defineProperty(CSSAnimation.prototype, 'animationName', {
  get() {
    return this._css.name;
  },
  configurable: true,
});

function cssRows(node) {
  const found = n.anim(1, [node], ['css']);
  const out = [];
  for (let i = 0; i + 7 < found.length; i += 8) {
    out.push({
      transition: found[i] === '1',
      node: Number(found[i + 1]),
      name: found[i + 2],
      duration: Number(found[i + 3]),
      delay: Number(found[i + 4]),
      iterations: Number(found[i + 5]),
      current: Number(found[i + 6]),
      paused: found[i + 7] === '1',
    });
  }
  return out;
}

const cssRow = (animation) => {
  const info = animation._css;
  return cssRows(info.node).find((r) => r.transition === info.transition && r.name === info.name) || null;
};

function cssDo(animation, action, time) {
  const info = animation._css;
  n.anim(0, [info.node, info.transition ? 1 : 0, action, time], ['cssdo', info.name]);
  n.requestFrame();
}

function endCss(animation, cancel) {
  const info = animation._css;
  const s = animation[kAnimation];
  cssDo(animation, cancel, 0);
  cssAnimations.delete(info.key);
  if (!cancel) settle(s.finished, animation);
  fire(animation, cancel ? 'cancel' : 'finish', null);
}

function cssAnimationsOf(node) {
  return cssRows(node).map((row) => {
    const key = `${row.transition} ${row.node} ${row.name}`;
    let animation = cssAnimations.get(key);
    if (animation === undefined || animation[kAnimation].finished.settled) {
      animation = row.transition ? new CSSTransition(null) : new CSSAnimation(null);
      animation._css = Object.assign(row, { key, target: wrap(row.node) });
      cssAnimations.set(key, animation);
    }
    return animation;
  });
}

// Transitions first, then the animations of sheets, then those of scripts.
function animationsOf(matches, node) {
  const sheets = cssAnimationsOf(node);
  sheets.sort((a, b) => (b._css.transition ? 1 : 0) - (a._css.transition ? 1 : 0));
  const scripts = [...liveAnimations]
    .filter((a) => relevant(a) && matches(a[kAnimation].effect[kEffect].target))
    .sort((a, b) => a[kAnimation].id - b[kAnimation].id);
  return { sheets, scripts };
}

const animatable = {
  animate(keyframes, options) {
    const given = typeof options === 'number' ? { duration: options } : options || {};
    const effect = new KeyframeEffect(this, keyframes, given);
    const animation = new Animation(effect, given.timeline === undefined ? documentTimeline : given.timeline);
    if (given.id !== undefined) animation.id = given.id;
    animation.play();
    return animation;
  },
  getAnimations(options) {
    const subtree = !!(options && options.subtree);
    const within = (target) => target === this || (subtree && target !== null && this.contains(target));
    const found = animationsOf(within, subtree ? -1 : this[kId]);
    return found.sheets.filter((a) => within(a._css.target)).concat(found.scripts);
  },
};

mixin(Element.prototype, animatable);
mixin(Document.prototype, {
  get timeline() {
    return documentTimeline;
  },
  getAnimations() {
    const found = animationsOf((target) => target.isConnected, -1);
    return found.sheets.concat(found.scripts);
  },
});
