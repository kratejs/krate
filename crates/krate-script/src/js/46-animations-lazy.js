// What stands for `45-animations.js` in the engine until a script asks for any
// of it: most pages never do, and do not make its classes. Compiled pages have
// a part for it instead.

let madeAnimations = null;
// Set once there are animations to start.
let frameAnimations = null;

function animationsOfScripts() {
  if (madeAnimations === null) {
    madeAnimations = n.animationsModule()({
      n, kId, wrap, mixin, domError, queueTask, queueMicrotask, setTimeout, clearTimeout, performance,
      Element, Document, EventTarget, Event,
    });
    frameAnimations = madeAnimations.startAnimations;
  }
  return madeAnimations;
}

// Making them puts the members of `Element` and `Document` over these.
mixin(Element.prototype, {
  animate(keyframes, options) {
    animationsOfScripts();
    return this.animate(keyframes, options);
  },
  getAnimations(options) {
    animationsOfScripts();
    return this.getAnimations(options);
  },
});
mixin(Document.prototype, {
  get timeline() {
    animationsOfScripts();
    // Loading animations replaces this getter before the second read.
    // oxlint-disable-next-line unicorn/no-accessor-recursion
    return this.timeline;
  },
  getAnimations() {
    animationsOfScripts();
    return this.getAnimations();
  },
});

for (const name of [
  'Animation', 'AnimationEffect', 'AnimationPlaybackEvent', 'AnimationTimeline', 'CSSAnimation', 'CSSTransition',
  'DocumentTimeline', 'KeyframeEffect',
]) {
  const keep = (value) => Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
  Object.defineProperty(globalThis, name, {
    get() {
      const value = animationsOfScripts()[name];
      keep(value);
      return value;
    },
    set: keep,
    configurable: true,
  });
}
