// AsyncLocalStorage on the engine's own slot for it: what the slot holds
// follows every promise and await, so requests that take turns in one engine
// each see their own stores. A frame is an entry of a linked list.
(function (G, K) {
  'use strict';
  const get = G.__krate_frame, set = G.__krate_set_frame;
  delete G.__krate_frame;
  delete G.__krate_set_frame;

  function within(frame, fn, self, args) {
    const before = get();
    set(frame);
    try { return Reflect.apply(fn, self, args); } finally { set(before); }
  }

  class AsyncResource {
    #frame = get();
    constructor(type) { this.type = type; }
    runInAsyncScope(fn, self, ...args) { return within(this.#frame, fn, self, args); }
    bind(fn, self) { return AsyncResource.#bound(this.#frame, fn, self); }
    emitDestroy() { return this; }
    asyncId() { return 0; }
    triggerAsyncId() { return 0; }
    static bind(fn, _type, self) { return AsyncResource.#bound(get(), fn, self); }
    static #bound(frame, fn, self) {
      return function (...args) { return within(frame, fn, self === undefined ? this : self, args); };
    }
  }

  class AsyncLocalStorage {
    #default;
    constructor(options) {
      this.#default = options && options.defaultValue;
      this.name = (options && options.name) || '';
    }
    getStore() {
      for (let f = get(); f; f = f.next) if (f.store === this) return f.value;
      return this.#default;
    }
    run(value, fn, ...args) { return within({ store: this, value, next: get() }, fn, undefined, args); }
    exit(fn, ...args) { return this.run(undefined, fn, ...args); }
    enterWith(value) { set({ store: this, value, next: get() }); }
    disable() { this.enterWith(undefined); }
    static bind(fn) { return AsyncResource.bind(fn); }
    static snapshot() {
      const frame = get();
      return (fn, ...args) => within(frame, fn, undefined, args);
    }
  }

  // Timers keep the frame they were set in (webapi/timers.js).
  K.frame = get;
  K.within = within;
  K.asyncHooks = { AsyncLocalStorage, AsyncResource, executionAsyncId: () => 0, triggerAsyncId: () => 0 };
})(globalThis, globalThis[Symbol.for('krate.web')]);
