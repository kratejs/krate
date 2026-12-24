// Wrapper table, events and EventTarget. Everything in the prelude lives in
// one function scope; `n` holds the natives and never reaches the page.

const kId = Symbol('node');
const kGroup = Symbol('group');
const kL = Symbol('listeners');
const kState = Symbol('state');
const kLocal = Symbol('local');
const kNs = Symbol('ns');
// Set when the window and the document exist (the files after this one).
let windowTarget = null;
let documentTarget = null;

// Node id to WeakRef of its wrapper. A wrapper is kept alive by the group of
// its tree (see wrap), so the entry of a node in the document never dies.
// What some work is only done for when somebody listens.
const watched = { selection: false };
const table = new Map();
const registry = new FinalizationRegistry((id) => {
  const r = table.get(id);
  if (r !== undefined && r.deref() === undefined) {
    table.delete(id);
    n.untrack(id);
  }
});
// The wrappers of the document's own tree.
const docGroup = new Set();

class DOMException extends Error {
  constructor(message = '', name = 'Error') {
    super(message);
    this._name = String(name);
  }
  get name() {
    return this._name;
  }
  get code() {
    return DOMException._codes[this._name] || 0;
  }
}
DOMException._codes = {
  IndexSizeError: 1,
  HierarchyRequestError: 3,
  InvalidCharacterError: 5,
  NotFoundError: 8,
  NotSupportedError: 9,
  InvalidStateError: 11,
  SyntaxError: 12,
  InvalidAccessError: 15,
  SecurityError: 18,
  NetworkError: 19,
  AbortError: 20,
  QuotaExceededError: 22,
  TimeoutError: 23,
  DataCloneError: 25,
};
const domError = (name, message) => new DOMException(message, name);

// Events.

const NONE = 0;
const CAPTURING = 1;
const AT_TARGET = 2;
const BUBBLING = 3;

class Event {
  constructor(type, init) {
    if (arguments.length === 0) throw new TypeError("Failed to construct 'Event': 1 argument required, but only 0 present.");
    this._type = String(type);
    this._bubbles = !!(init && init.bubbles);
    this._cancelable = !!(init && init.cancelable);
    this._composed = !!(init && init.composed);
    this._target = null;
    this._current = null;
    this._phase = NONE;
    this._stop = false;
    this._stopNow = false;
    this._canceled = false;
    this._passive = false;
    this._trusted = false;
    this._dispatching = false;
    this._time = n.now();
    this._path = null;
  }
  get type() {
    return this._type;
  }
  get target() {
    return this._target;
  }
  get srcElement() {
    return this._target;
  }
  get currentTarget() {
    return this._current;
  }
  get eventPhase() {
    return this._phase;
  }
  get bubbles() {
    return this._bubbles;
  }
  get cancelable() {
    return this._cancelable;
  }
  get composed() {
    return this._composed;
  }
  get defaultPrevented() {
    return this._canceled;
  }
  get returnValue() {
    return !this._canceled;
  }
  set returnValue(v) {
    if (!v) this.preventDefault();
  }
  get cancelBubble() {
    return this._stop;
  }
  set cancelBubble(v) {
    if (v) this._stop = true;
  }
  get isTrusted() {
    return this._trusted;
  }
  get timeStamp() {
    return this._time;
  }
  preventDefault() {
    if (this._cancelable && !this._passive) this._canceled = true;
  }
  stopPropagation() {
    this._stop = true;
  }
  stopImmediatePropagation() {
    this._stop = true;
    this._stopNow = true;
  }
  composedPath() {
    if (!this._path) return [];
    return this._shadow ? visiblePath(this._path, this._current) : this._path.slice();
  }
  initEvent(type, bubbles, cancelable) {
    if (this._dispatching) return;
    this._type = String(type);
    this._bubbles = !!bubbles;
    this._cancelable = !!cancelable;
  }
}
for (const [k, v] of [['NONE', 0], ['CAPTURING_PHASE', 1], ['AT_TARGET', 2], ['BUBBLING_PHASE', 3]]) {
  Object.defineProperty(Event, k, { value: v, enumerable: true });
  Object.defineProperty(Event.prototype, k, { value: v, enumerable: true });
}

// Defines read-only attributes that come from the init dictionary.
function initFields(cls, fields) {
  for (const name of Object.keys(fields)) {
    Object.defineProperty(cls.prototype, name, {
      get() {
        const v = this._i[name];
        return v === undefined ? fields[name] : v;
      },
      enumerable: true,
      configurable: true,
    });
  }
}

class CustomEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._detail = init && init.detail !== undefined ? init.detail : null;
  }
  get detail() {
    return this._detail;
  }
  initCustomEvent(type, bubbles, cancelable, detail) {
    this.initEvent(type, bubbles, cancelable);
    this._detail = detail;
  }
}

class UIEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
  get view() {
    return this._i.view === undefined ? null : this._i.view;
  }
  get detail() {
    return this._i.detail === undefined ? 0 : this._i.detail;
  }
  get which() {
    if (this._i.which !== undefined) return this._i.which;
    if (this instanceof KeyboardEvent) return this.keyCode;
    if (this instanceof MouseEvent) return this._i.button === undefined ? 1 : this._i.button + 1;
    return 0;
  }
}

class MouseEvent extends UIEvent {
  get pageX() {
    return this.clientX + n.vp()[2];
  }
  get pageY() {
    return this.clientY + n.vp()[3];
  }
  get x() {
    return this.clientX;
  }
  get y() {
    return this.clientY;
  }
  get offsetX() {
    const t = this._target;
    return t && t[kId] !== undefined ? this.clientX - n.rect(t[kId])[0] : this.clientX;
  }
  get offsetY() {
    const t = this._target;
    return t && t[kId] !== undefined ? this.clientY - n.rect(t[kId])[1] : this.clientY;
  }
  getModifierState(key) {
    return !!this._i[{ Control: 'ctrlKey', Shift: 'shiftKey', Alt: 'altKey', Meta: 'metaKey' }[key]];
  }
}
initFields(MouseEvent, {
  screenX: 0,
  screenY: 0,
  clientX: 0,
  clientY: 0,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  metaKey: false,
  button: 0,
  buttons: 0,
  relatedTarget: null,
  movementX: 0,
  movementY: 0,
});

class PointerEvent extends MouseEvent {}
initFields(PointerEvent, {
  pointerId: 0,
  width: 1,
  height: 1,
  pressure: 0,
  tangentialPressure: 0,
  tiltX: 0,
  tiltY: 0,
  twist: 0,
  pointerType: '',
  isPrimary: false,
});

class Touch {
  constructor(init) {
    Object.assign(this, { clientX: 0, clientY: 0, screenX: 0, screenY: 0, pageX: 0, pageY: 0, radiusX: 0, radiusY: 0, rotationAngle: 0, force: 0 }, init);
  }
}

class TouchList extends Array {
  item(i) {
    return this[i] === undefined ? null : this[i];
  }
}

// A list of an event, once made a list with `item`.
function fingersOf(event, name) {
  const list = event._i[name];
  if (list instanceof TouchList) return list;
  return (event._i[name] = TouchList.from(list || []));
}

class TouchEvent extends UIEvent {
  get touches() {
    return fingersOf(this, 'touches');
  }
  get targetTouches() {
    return fingersOf(this, 'targetTouches');
  }
  get changedTouches() {
    return fingersOf(this, 'changedTouches');
  }
}
initFields(TouchEvent, { shiftKey: false, ctrlKey: false, altKey: false, metaKey: false });

class WheelEvent extends MouseEvent {}
initFields(WheelEvent, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });

class DragEvent extends MouseEvent {}
initFields(DragEvent, { dataTransfer: null });

const KEY_CODES = {
  Backspace: 8,
  Tab: 9,
  Enter: 13,
  Shift: 16,
  Control: 17,
  Alt: 18,
  Escape: 27,
  ' ': 32,
  PageUp: 33,
  PageDown: 34,
  End: 35,
  Home: 36,
  ArrowLeft: 37,
  ArrowUp: 38,
  ArrowRight: 39,
  ArrowDown: 40,
  Delete: 46,
  Meta: 91,
  Dead: 229,
  Process: 229,
};

class KeyboardEvent extends UIEvent {
  get keyCode() {
    if (this._i.keyCode !== undefined) return this._i.keyCode;
    const key = this.key;
    if (KEY_CODES[key] !== undefined) return KEY_CODES[key];
    return key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0;
  }
  get charCode() {
    return this._i.charCode === undefined ? 0 : this._i.charCode;
  }
  getModifierState(key) {
    return !!this._i[{ Control: 'ctrlKey', Shift: 'shiftKey', Alt: 'altKey', Meta: 'metaKey' }[key]];
  }
}
initFields(KeyboardEvent, {
  key: '',
  code: '',
  location: 0,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  metaKey: false,
  repeat: false,
  isComposing: false,
});

class InputEvent extends UIEvent {
  getTargetRanges() {
    return this._ranges === undefined ? [] : this._ranges;
  }
}
initFields(InputEvent, { data: null, inputType: '', isComposing: false, dataTransfer: null });

class CompositionEvent extends UIEvent {}
initFields(CompositionEvent, { data: '' });

class FocusEvent extends UIEvent {}
initFields(FocusEvent, { relatedTarget: null });

class SubmitEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(SubmitEvent, { submitter: null });

class ErrorEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(ErrorEvent, { message: '', filename: '', lineno: 0, colno: 0, error: undefined });

class PromiseRejectionEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(PromiseRejectionEvent, { promise: undefined, reason: undefined });

class PopStateEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(PopStateEvent, { state: null });

class HashChangeEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(HashChangeEvent, { oldURL: '', newURL: '' });

class StorageEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(StorageEvent, { key: null, oldValue: null, newValue: null, url: '', storageArea: null });

class MediaQueryListEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(MediaQueryListEvent, { media: '', matches: false });

class PageTransitionEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(PageTransitionEvent, { persisted: false });

class ToggleEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(ToggleEvent, { oldState: '', newState: '' });

class AnimationEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(AnimationEvent, { animationName: '', elapsedTime: 0, pseudoElement: '' });

class TransitionEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(TransitionEvent, { propertyName: '', elapsedTime: 0, pseudoElement: '' });

class ClipboardEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(ClipboardEvent, { clipboardData: null });

class ProgressEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(ProgressEvent, { lengthComputable: false, loaded: 0, total: 0 });

class MessageEvent extends Event {
  constructor(type, init) {
    super(type, init);
    this._i = init || {};
  }
}
initFields(MessageEvent, { data: null, origin: '', lastEventId: '', source: null, ports: [] });

// Uncaught exceptions: the console sink, then an `error` event on window.
let reporting = false;
function reportError(e) {
  let message;
  let stack = '';
  try {
    if (e instanceof Error) {
      message = `${e.name}: ${e.message}`;
      stack = String(e.stack || '');
    } else {
      message = String(e);
    }
  } catch {
    message = 'uncaught exception';
  }
  n.log(3, `Uncaught ${message}`, stack);
  if (reporting || windowTarget === null) return;
  reporting = true;
  try {
    // The top frame of the stack is where it was thrown.
    const at = /\(?((?:https?:|blob:)[^\s()]+):(\d+):(\d+)\)?/.exec(stack);
    const where = at === null ? {} : { filename: at[1], lineno: +at[2], colno: +at[3] };
    const ev = new ErrorEvent('error', { cancelable: true, message: `Uncaught ${message}`, error: e, ...where });
    dispatch(windowTarget, ev, false);
  } finally {
    reporting = false;
  }
}

// EventTarget. Listeners are kept on the target object itself.

function flatten(options) {
  return typeof options === 'boolean' ? options : !!(options && options.capture);
}

class EventTarget {
  addEventListener(type, callback, options) {
    // Called as a bare function, the target is the window.
    const self = this === undefined || this === null ? globalThis : this;
    if (callback === null || callback === undefined) return;
    type = String(type);
    if (type === 'selectionchange') watched.selection = true;
    const capture = flatten(options);
    const o = options !== null && typeof options === 'object' ? options : null;
    let map = self[kL];
    if (map === undefined) {
      map = new Map();
      Object.defineProperty(self, kL, { value: map, writable: true, configurable: true });
    }
    let list = map.get(type);
    if (list === undefined) map.set(type, (list = []));
    for (const l of list) if (l.cb === callback && l.capture === capture) return;
    const l = {
      cb: callback,
      capture,
      once: !!(o && o.once),
      // As in browsers, a touch listener at the root cannot prevent unless it says so.
      passive: o !== null && o.passive !== undefined ? !!o.passive : (type === 'touchstart' || type === 'touchmove') && (self === globalThis || self === windowTarget || self === self.ownerDocument || self === globalThis.document || (self.ownerDocument != null && self === self.ownerDocument.body)),
      removed: false,
    };
    const signal = o && o.signal;
    if (signal) {
      if (signal.aborted) return;
      signal.addEventListener('abort', () => self.removeEventListener(type, callback, capture), { once: true });
    }
    list.push(l);
  }
  removeEventListener(type, callback, options) {
    const self = this === undefined || this === null ? globalThis : this;
    const map = self[kL];
    if (map === undefined) return;
    const list = map.get(String(type));
    if (list === undefined) return;
    const capture = flatten(options);
    for (let i = 0; i < list.length; i++) {
      const l = list[i];
      if (l.cb === callback && l.capture === capture) {
        l.removed = true;
        list.splice(i, 1);
        return;
      }
    }
  }
  dispatchEvent(event) {
    if (!(event instanceof Event)) throw new TypeError("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'.");
    if (event._dispatching) throw domError('InvalidStateError', 'The event is already being dispatched.');
    event._trusted = false;
    return scriptDispatch(this === undefined || this === null ? globalThis : this, event);
  }
}

// Calls the listeners of one target for one phase.
function invoke(target, ev, phase, checkpoint, only) {
  const map = target[kL];
  const handler = target[kOn] !== undefined ? target[kOn][ev._type] : undefined;
  if (map === undefined && handler === undefined && !inlineHandlers) return;
  let list = map !== undefined ? map.get(ev._type) : undefined;
  ev._current = target;
  ev._phase = phase;
  // The handler attribute (`onclick`) takes part as a bubble listener.
  if (phase !== CAPTURING) {
    let fn = handler;
    if (fn === undefined && inlineHandlers && target[kId] !== undefined && target.nodeType === 1) {
      fn = inlineHandler(target, ev._type);
    }
    if (typeof fn === 'function') {
      list = list ? list.concat({ cb: fn, capture: false, once: false, passive: false, removed: false, attr: true }) : [{ cb: fn, capture: false, once: false, passive: false, removed: false, attr: true }];
    }
  }
  if (list === undefined || list.length === 0) return;
  const snapshot = list.length === 1 ? list : list.slice();
  for (let pass = phase === AT_TARGET ? only || 0 : 1; pass < (only === 0 ? 1 : 2); pass++) {
    for (let i = 0; i < snapshot.length; i++) {
      const l = snapshot[i];
      if (l.removed) continue;
      if (phase === CAPTURING && !l.capture) continue;
      if (phase === BUBBLING && l.capture) continue;
      if (phase === AT_TARGET && l.capture !== (pass === 0)) continue;
      if (l.once) target.removeEventListener(ev._type, l.cb, l.capture);
      ev._passive = l.passive;
      try {
        const cb = l.cb;
        if (typeof cb === 'function') {
          const r = cb.call(target, ev);
          if (l.attr && r === false) ev.preventDefault();
        } else if (cb && typeof cb.handleEvent === 'function') cb.handleEvent(ev);
      } catch (e) {
        reportError(e);
      }
      ev._passive = false;
      if (checkpoint) n.drain();
      if (ev._stopNow) return;
    }
  }
}

// The event path of a target: itself, its ancestors, and the window after
// the document.
function eventPath(target, ev) {
  const path = [target];
  if (target[kId] !== undefined) {
    let p = target.parentNode;
    while (p !== null) {
      path.push(p);
      p = p.parentNode;
    }
    if (path[path.length - 1] === documentTarget && ev._type !== 'load') path.push(windowTarget);
  }
  return path;
}

// Runs the listeners. Returns false when the default action was prevented.
// Shadow roots made (see 35-shadow.js), custom elements defined, and both
// together: what mutations and events look at first.
let shadowCount = 0;
let customCount = 0;
let reactions = 0;

function dispatch(target, ev, checkpoint) {
  if (shadowCount > 0 && target[kId] !== undefined) return shadowDispatch(target, ev, checkpoint);
  const path = eventPath(target, ev);
  ev._dispatching = true;
  ev._target = target;
  ev._path = path;
  ev._stop = false;
  ev._stopNow = false;
  try {
    for (let i = path.length - 1; i > 0 && !ev._stop; i--) invoke(path[i], ev, CAPTURING, checkpoint);
    if (!ev._stop) invoke(target, ev, AT_TARGET, checkpoint);
    if (ev._bubbles) for (let i = 1; i < path.length && !ev._stop; i++) invoke(path[i], ev, BUBBLING, checkpoint);
  } finally {
    ev._dispatching = false;
    ev._phase = NONE;
    ev._current = null;
    ev._path = null;
  }
  return !ev._canceled;
}

class AbortSignal extends EventTarget {
  constructor() {
    super();
    this._aborted = false;
    this._reason = undefined;
  }
  get aborted() {
    return this._aborted;
  }
  get reason() {
    return this._reason;
  }
  throwIfAborted() {
    if (this._aborted) throw this._reason;
  }
  static abort(reason) {
    const s = new AbortSignal();
    s._aborted = true;
    s._reason = reason === undefined ? domError('AbortError', 'signal is aborted without reason') : reason;
    return s;
  }
  static timeout(ms) {
    const s = new AbortSignal();
    setTimeout(() => abortSignal(s, domError('TimeoutError', 'signal timed out')), ms);
    return s;
  }
  static any(signals) {
    const s = new AbortSignal();
    for (const o of signals) {
      if (o.aborted) {
        abortSignal(s, o.reason);
        break;
      }
      o.addEventListener('abort', () => abortSignal(s, o.reason), { once: true });
    }
    return s;
  }
}
function abortSignal(signal, reason) {
  if (signal._aborted) return;
  signal._aborted = true;
  signal._reason = reason === undefined ? domError('AbortError', 'signal is aborted without reason') : reason;
  dispatch(signal, new Event('abort'), false);
}
class AbortController {
  constructor() {
    this._signal = new AbortSignal();
  }
  get signal() {
    return this._signal;
  }
  abort(reason) {
    abortSignal(this._signal, reason);
  }
}

// Event handler attributes: `el.onclick = fn`.
const kOn = Symbol('on');
// The window, the document and the elements share the accessors of a name.
const handlerProps = new Map();
function handlerProp(name) {
  let prop = handlerProps.get(name);
  if (prop === undefined) {
    prop = {
      get() {
        const on = this[kOn];
        const fn = on !== undefined ? on[name] : undefined;
        if (fn !== undefined) return fn;
        if (this[kId] !== undefined && this.nodeType === 1) return inlineHandler(this, name) || null;
        return null;
      },
      set(fn) {
        let on = this[kOn];
        if (on === undefined) Object.defineProperty(this, kOn, { value: (on = {}), writable: true, configurable: true });
        on[name] = typeof fn === 'function' ? fn : null;
      },
      enumerable: true,
      configurable: true,
    };
    handlerProps.set(name, prop);
  }
  return prop;
}
function defineHandlers(proto, names) {
  for (const name of names) Object.defineProperty(proto, `on${name}`, handlerProp(name));
}
const HANDLER_NAMES = (
  'abort blur cancel change click close contextmenu copy cut dblclick drag dragend dragenter dragleave dragover dragstart drop ' +
  'error focus focusin focusout input invalid keydown keypress keyup load mousedown mouseenter mouseleave mousemove mouseout ' +
  'mouseover mouseup paste pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup ' +
  'reset resize scroll scrollend select submit toggle touchcancel touchend touchmove touchstart transitionend animationend ' +
  'animationstart animationiteration animationcancel transitionrun transitionstart transitioncancel wheel beforeinput'
).split(' ');

// Whether any element carries a handler content attribute (`onclick="..."`).
// Checked once per page and whenever one is set, so pages without them pay
// nothing per event.
let inlineHandlers = false;
const kInline = Symbol('inline');
function inlineHandler(el, type) {
  const src = n.attr(el[kId], `on${type}`);
  if (src === undefined) return undefined;
  let cache = el[kInline];
  if (cache === undefined) Object.defineProperty(el, kInline, { value: (cache = {}), writable: true });
  const hit = cache[type];
  if (hit !== undefined && hit.src === src) return hit.fn;
  let fn;
  try {
    fn = new Function('event', src);
  } catch (e) {
    reportError(e);
    fn = null;
  }
  cache[type] = { src, fn };
  return fn;
}
