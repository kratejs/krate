// Scripts of the document, the window object and the entry points the
// embedder calls.

let moduleLoads = 0;
let inlineModules = 0;
let documentHidden = n.pageHidden();

function scriptType(el) {
  const t = (n.attr(el[kId], 'type') || '').trim().toLowerCase();
  if (t === '' || t === 'text/javascript' || t === 'application/javascript' || t === 'text/ecmascript' || t === 'application/ecmascript' || t === 'application/x-javascript') return 'classic';
  if (t === 'module') return 'module';
  if (t === 'importmap') return 'importmap';
  return 'data';
}

// The name the build gives a script of a page in its manifest: the path of
// its src, or "inline:" and FNV-1a (32 bits) of its text as UTF-16 code
// units (scriptName in packages/compiler/internal/build/nativescripts.go).
function scriptName(el, url) {
  if (url !== null) {
    try {
      return new URL(url).pathname;
    } catch {
      return '';
    }
  }
  if (n.attr(el[kId], 'src') !== undefined) return '';
  const text = el.textContent;
  let h = 0x811C9DC5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return 'inline:' + (h >>> 0).toString(16).padStart(8, '0');
}

function scriptUrl(el) {
  const src = n.attr(el[kId], 'src');
  if (src === undefined) return null;
  try {
    return new URL(src, documentTarget.baseURI).href;
  } catch {
    return null;
  }
}

function fireScriptEvent(el, type) {
  const ev = new Event(type);
  ev._trusted = true;
  dispatch(el, ev, false);
}

// Evaluates a classic script. `text` undefined means the source could not
// be loaded.
function runClassic(el, text, url) {
  if (text === undefined) {
    n.log(3, `Failed to load resource: ${url}`, '');
    fireScriptEvent(el, 'error');
    return;
  }
  const previous = currentScript;
  currentScript = el;
  try {
    n.evalScript(text, url);
  } catch (e) {
    reportError(e);
  } finally {
    currentScript = previous;
  }
  n.drain();
  if (n.attr(el[kId], 'src') !== undefined) fireScriptEvent(el, 'load');
}

// Evaluates a module script; the promise settles when it has run.
function runModule(el) {
  const url = scriptUrl(el);
  moduleLoads++;
  let p;
  try {
    p = url !== null ? import(url) : n.evalModule(el.textContent, `${locationHref().split('#')[0]}#module-${++inlineModules}`);
  } catch (e) {
    p = Promise.reject(e);
  }
  return Promise.resolve(p).then(
    () => {
      moduleLoads--;
      if (url !== null) fireScriptEvent(el, 'load');
    },
    (e) => {
      moduleLoads--;
      reportError(e);
      if (url !== null) fireScriptEvent(el, 'error');
    }
  );
}

// A script element created by a script and now in the document.
function startScript(el) {
  const s = stateOf(el);
  if (!s.fresh || !el.isConnected) return;
  const type = scriptType(el);
  const url = scriptUrl(el);
  if (type === 'classic' && url === null && el.textContent === '') return;
  s.fresh = false;
  pendingScripts--;
  if (type === 'module') {
    runModule(el);
  } else if (type === 'classic') {
    if (url !== null) {
      moduleLoads++;
      queueTask(() => {
        moduleLoads--;
        runClassic(el, n.read(url), url);
      });
    } else runClassic(el, el.textContent, locationHref());
  } else if (type === 'importmap') n.importMap(el.textContent, documentTarget.baseURI);
}

// Runs the scripts the parser found, in the order the HTML standard gives
// them: classic scripts in document order, then deferred and module scripts,
// then DOMContentLoaded; async scripts when their turn comes; then load.
function boot() {
  // The parser set the selectedness of the options it made.
  for (const select of documentTarget.querySelectorAll('select')) selectedOptions(select);
  for (const el of documentTarget.querySelectorAll('[id]')) nameId(el.id);
  const deferred = [];
  const asyncs = [];
  // An engine attached to a page whose logic is compiled runs the shared
  // runtime only (see Embed::attach_idle): the embedder names the scripts.
  const only = typeof globalThis.__krateOnlyScripts === 'string' ? new RegExp(globalThis.__krateOnlyScripts) : null;
  // Or it runs the page's scripts that are independent of its components
  // (Embed::loaded_only): the embedder names them.
  const onlyList = Array.isArray(globalThis.__krateOnlyScriptList) ? globalThis.__krateOnlyScriptList : null;
  for (const el of documentTarget.querySelectorAll('script')) {
    const type = scriptType(el);
    if (type === 'data') continue;
    if (type === 'importmap') {
      n.importMap(el.textContent, documentTarget.baseURI);
      continue;
    }
    if (n.attr(el[kId], 'nomodule') !== undefined && type === 'classic') continue;
    const url = scriptUrl(el);
    if (only !== null && (url === null || !only.test(url))) continue;
    // A script of another origin is named by its whole address: its path
    // alone could be that of a script of the page.
    if (onlyList !== null && !onlyList.includes(url) && !onlyList.includes(scriptName(el, url))) continue;
    const isAsync = n.attr(el[kId], 'async') !== undefined;
    if (type === 'module') {
      (isAsync ? asyncs : deferred).push(el);
    } else if (url !== null) {
      if (isAsync) asyncs.push(el);
      else if (n.attr(el[kId], 'defer') !== undefined) deferred.push(el);
      else runClassic(el, n.read(url), url);
    } else if (n.attr(el[kId], 'src') === undefined) {
      runClassic(el, el.textContent, locationHref());
    }
  }
  moduleLoads++;
  const runOne = (el) => {
    if (scriptType(el) === 'module') return runModule(el);
    const url = scriptUrl(el);
    runClassic(el, n.read(url), url);
    return undefined;
  };
  let chain = n.lateScripts() === 1 ? new Promise((resolve) => queueTask(resolve)) : Promise.resolve();
  for (const el of deferred) chain = chain.then(() => runOne(el));
  chain
    .then(() => {
      readyState = 'interactive';
      navigationEntry.name = String(currentUrl.href);
      navigationEntry.domInteractive = n.now();
      dispatch(documentTarget, trusted(new Event('readystatechange')), false);
      navigationEntry.domContentLoadedEventStart = n.now();
      dispatch(documentTarget, trusted(new Event('DOMContentLoaded', { bubbles: true })), false);
      navigationEntry.domContentLoadedEventEnd = n.now();
      return Promise.all(asyncs.map((el) => new Promise((resolve) => queueTask(() => resolve(runOne(el))))));
    })
    .then(() => {
      queueTask(() => {
        moduleLoads--;
        readyState = 'complete';
        navigationEntry.domComplete = n.now();
        dispatch(documentTarget, trusted(new Event('readystatechange')), false);
        navigationEntry.loadEventStart = n.now();
        dispatch(windowTarget, trusted(new Event('load')), true);
        navigationEntry.loadEventEnd = n.now();
        navigationEntry.duration = navigationEntry.loadEventEnd;
        dispatch(windowTarget, trusted(new PageTransitionEvent('pageshow', { persisted: false })), true);
        const hash = currentUrl.hash;
        if (hash.length > 1 && n.vp()[3] === 0) n.scrollToFragment(hash.slice(1));
      });
    });
}

function trusted(ev) {
  ev._trusted = true;
  return ev;
}

// The page is about to be replaced.
function unload() {
  dispatch(windowTarget, trusted(new PageTransitionEvent('pagehide', { persisted: false })), false);
}

function unhandled(reason) {
  const ev = new PromiseRejectionEvent('unhandledrejection', { cancelable: true, reason });
  ev._trusted = true;
  if (!dispatch(windowTarget, ev, false)) return;
  let message;
  let stack = '';
  try {
    if (reason instanceof Error) {
      message = `${reason.name}: ${reason.message}`;
      stack = String(reason.stack || '');
    } else message = inspect(reason, 0, []);
  } catch {
    message = 'unknown';
  }
  n.log(3, `Uncaught (in promise) ${message}`, stack);
}

// For the embedder's `eval`: the value as JSON, awaited when it is a
// promise. The caller polls `done` while it runs the event loop.
function evalStart(source) {
  const box = { done: false, ok: true, json: 'null' };
  const finish = (v) => {
    box.done = true;
    try {
      const json = JSON.stringify(v === undefined ? null : v, (k, x) => (x !== null && typeof x === 'object' && x[kId] !== undefined ? inspect(x, 1, []) : typeof x === 'bigint' ? String(x) : x));
      box.json = json === undefined ? 'null' : json;
    } catch (e) {
      box.ok = false;
      box.json = String(e);
    }
  };
  const fail = (e) => {
    box.done = true;
    box.ok = false;
    box.json = e instanceof Error ? `${e.name}: ${e.message}` : String(e);
  };
  try {
    // The script engine evaluates this source in the document realm.
    // oxlint-disable-next-line eslint/no-eval
    const v = (0, eval)(source);
    if (v !== null && typeof v === 'object' && typeof v.then === 'function') v.then(finish, fail);
    else finish(v);
  } catch (e) {
    fail(e);
  }
  return box;
}

class Window extends EventTarget {}
class History {}
class Location {}
class Crypto {}
class Navigator {}
class Performance extends EventTarget {}
class Screen {}
Object.setPrototypeOf(history, History.prototype);
Object.setPrototypeOf(location, Location.prototype);
Object.setPrototypeOf(crypto, Crypto.prototype);
Object.setPrototypeOf(navigator, Navigator.prototype);
Object.setPrototypeOf(performance, Performance.prototype);
Object.setPrototypeOf(screen, Screen.prototype);
defineHandlers(
  Window.prototype,
  HANDLER_NAMES.filter((x) => x !== 'error' && !x.startsWith('touch')).concat(['popstate', 'hashchange', 'beforeunload', 'unload', 'pagehide', 'pageshow', 'message', 'storage', 'unhandledrejection', 'rejectionhandled', 'online', 'offline', 'languagechange', 'DOMContentLoaded'])
);
defineHandlers(Document.prototype, HANDLER_NAMES.concat(['readystatechange', 'visibilitychange', 'selectionchange', 'DOMContentLoaded']));

// As browsers write a date in en-US, without the zeros the engine pads with.
for (const name of ['toLocaleString', 'toLocaleDateString', 'toLocaleTimeString']) {
  const padded = Date.prototype[name];
  // Install browser date formatting in this document realm.
  // oxlint-disable-next-line eslint/no-extend-native
  Object.defineProperty(Date.prototype, name, {
    value() {
      return padded.call(this).replace(/(^|, )0?(\d+)([/:])/g, '$1$2$3').replace(/^(\d+)\/0/, '$1/');
    },
    writable: true,
    configurable: true,
  });
}

// Elements are names of the window by their ids, behind everything it has. A
// proxy here would answer for every unknown global, and reading one has to
// throw, so each id is a getter of its own.
const named = Object.create(EventTarget.prototype);
Object.setPrototypeOf(Window.prototype, named);
function nameId(name) {
  if (name === '' || name in windowTarget) return;
  Object.defineProperty(named, name, {
    get: () => documentTarget.getElementById(name) ?? undefined,
    // A new global is the window's own.
    set(value) {
      Reflect.defineProperty(this, name, { value, writable: true, enumerable: true, configurable: true });
    },
    configurable: true,
  });
}
Object.setPrototypeOf(globalThis, Window.prototype);
windowTarget = globalThis;
mainDocId = n.docId();
documentTarget = wrap(mainDocId);
inlineHandlers = n.hasInline() === 1;

// The time of the page when the embedder drives a virtual clock.
if (n.virtual() === 1) {
  const RealDate = Date;
  const FakeDate = function Date(...args) {
    if (!new.target) return new RealDate(n.epoch() + n.now()).toString();
    const d = args.length === 0 ? new RealDate(n.epoch() + n.now()) : new RealDate(...args);
    Object.setPrototypeOf(d, new.target.prototype);
    return d;
  };
  FakeDate.prototype = RealDate.prototype;
  Object.defineProperty(RealDate.prototype, 'constructor', { value: FakeDate, writable: true, configurable: true });
  FakeDate.now = () => Math.floor(n.epoch() + n.now());
  FakeDate.parse = RealDate.parse;
  FakeDate.UTC = RealDate.UTC;
  globalThis.Date = FakeDate;
}

function scrollWindow(x, y, relative) {
  const vp = n.vp();
  let left = relative ? vp[2] : undefined;
  let top = relative ? vp[3] : undefined;
  if (x !== null && typeof x === 'object') {
    if (x.left !== undefined) left = (relative ? vp[2] : 0) + Number(x.left);
    if (x.top !== undefined) top = (relative ? vp[3] : 0) + Number(x.top);
  } else {
    left = (relative ? vp[2] : 0) + (Number(x) || 0);
    top = (relative ? vp[3] : 0) + (Number(y) || 0);
  }
  n.scrollTo(left === undefined ? vp[2] : left, top === undefined ? vp[3] : top);
}

const windowProps = {
  window: globalThis,
  self: globalThis,
  top: globalThis,
  parent: globalThis,
  frames: globalThis,
  document: documentTarget,
  history,
  navigator,
  screen,
  performance,
  console,
  crypto,
  localStorage,
  sessionStorage,
  CSS,
  name: '',
  length: 0,
  closed: false,
  opener: null,
  frameElement: null,
  isSecureContext: true,
  crossOriginIsolated: false,
  setTimeout: (fn, delay, ...args) => setTimer(fn, delay, args, false),
  setInterval: (fn, delay, ...args) => setTimer(fn, delay, args, true),
  clearTimeout: (id) => {
    timers.delete(id);
  },
  clearInterval: (id) => {
    timers.delete(id);
  },
  requestAnimationFrame,
  cancelAnimationFrame,
  requestIdleCallback: (fn, _options) => setTimer(() => fn({ didTimeout: false, timeRemaining: () => 50 }), 0, undefined, false),
  cancelIdleCallback: (id) => {
    timers.delete(id);
  },
  queueMicrotask: (fn) => {
    if (typeof fn !== 'function') throw new TypeError("Failed to execute 'queueMicrotask' on 'Window': parameter 1 is not of type 'Function'.");
    Promise.resolve().then(() => {
      try {
        fn();
      } catch (e) {
        reportError(e);
      }
    });
  },
  structuredClone: (v, o) => structuredClone(v, o),
  reportError: (e) => reportError(e),
  getComputedStyle,
  matchMedia: (q) => new MediaQueryList(q),
  getSelection: () => selection,
  fetch,
  btoa,
  atob,
  scrollTo: (x, y) => scrollWindow(x, y, false),
  scroll: (x, y) => scrollWindow(x, y, false),
  scrollBy: (x, y) => scrollWindow(x, y, true),
  alert: (m) => {
    const text = m === undefined ? '' : String(m);
    if (n.dialog(0, text, '') === undefined) n.log(1, `alert: ${text}`, '');
  },
  confirm: (m) => {
    const text = m === undefined ? '' : String(m);
    const answer = n.dialog(1, text, '');
    if (answer === undefined) n.log(1, `confirm: ${text}`, '');
    return answer !== undefined && answer !== '';
  },
  prompt: (m, d) => {
    const text = m === undefined ? '' : String(m);
    const answer = n.dialog(2, text, d === undefined ? '' : String(d));
    if (answer === undefined) n.log(1, `prompt: ${text}`, '');
    return answer === undefined || answer === '' ? null : answer.slice(1);
  },
  open: (url) => {
    if (url !== undefined) n.openExternal(new URL(String(url), documentTarget.baseURI).href);
    return null;
  },
  close: () => n.close(),
  stop() {},
  print() {},
  focus() {},
  blur() {},
  postMessage: (data) => {
    const clone = structuredClone(data);
    queueTask(() => dispatch(windowTarget, trusted(new MessageEvent('message', { data: clone, origin: locationOrigin(), source: globalThis })), true));
  },
  // Constructors.
  Window,
  History,
  Location,
  Crypto,
  Navigator,
  Performance,
  Screen,
  EventTarget,
  Event,
  CustomEvent,
  UIEvent,
  MouseEvent,
  PointerEvent,
  Touch,
  TouchList,
  TouchEvent,
  WheelEvent,
  DragEvent,
  KeyboardEvent,
  InputEvent,
  CompositionEvent,
  FocusEvent,
  SubmitEvent,
  ErrorEvent,
  PromiseRejectionEvent,
  PopStateEvent,
  HashChangeEvent,
  StorageEvent,
  MediaQueryListEvent,
  PageTransitionEvent,
  ToggleEvent,
  AnimationEvent,
  TransitionEvent,
  ClipboardEvent,
  ProgressEvent,
  MessageEvent,
  AbortController,
  AbortSignal,
  DOMException,
  Node,
  CharacterData,
  Text,
  Comment,
  DocumentFragment,
  Document,
  HTMLDocument: Document,
  Element,
  HTMLElement,
  HTMLUnknownElement,
  SVGElement,
  SVGGraphicsElement,
  SVGSVGElement,
  SVGTextContentElement,
  SVGTextPositioningElement,
  SVGTextElement,
  SVGGeometryElement,
  SVGPathElement,
  MathMLElement,
  HTMLAnchorElement,
  HTMLAreaElement,
  HTMLLinkElement,
  HTMLImageElement,
  HTMLTemplateElement,
  HTMLScriptElement,
  HTMLCanvasElement,
  HTMLMediaElement,
  HTMLVideoElement,
  HTMLAudioElement,
  HTMLDetailsElement,
  HTMLDialogElement,
  HTMLInputElement,
  HTMLTextAreaElement,
  HTMLButtonElement,
  HTMLOptionElement,
  HTMLSelectElement,
  HTMLLabelElement,
  HTMLFieldSetElement,
  HTMLFormElement,
  NodeList,
  HTMLCollection,
  NamedNodeMap,
  Attr,
  DOMTokenList,
  CSSStyleDeclaration,
  DOMRect,
  DOMRectReadOnly,
  NodeFilter,
  TreeWalker,
  NodeIterator,
  Range,
  StaticRange,
  Selection,
  DataTransfer,
  DataTransferItem,
  DataTransferItemList,
  ClipboardItem,
  FileList,
  DOMParser,
  XMLSerializer,
  DOMImplementation,
  MutationObserver,
  ResizeObserver,
  IntersectionObserver,
  MediaQueryList,
  Storage,
  URL,
  URLSearchParams,
  TextEncoder,
  TextDecoder,
  TextEncoderStream,
  TextDecoderStream,
  Headers,
  Request,
  Response,
  Blob,
  File,
  FormData,
  ReadableStream,
  WritableStream,
  TransformStream,
  XMLHttpRequest,
  XMLHttpRequestEventTarget,
  Image: function Image(width, height) {
    const img = documentTarget.createElement('img');
    if (width !== undefined) img.setAttribute('width', String(width));
    if (height !== undefined) img.setAttribute('height', String(height));
    return img;
  },
  Option: function Option(text, value, defaultSelected, selected) {
    const o = documentTarget.createElement('option');
    if (text !== undefined) o.textContent = String(text);
    if (value !== undefined) o.setAttribute('value', String(value));
    if (defaultSelected) o.setAttribute('selected', '');
    if (selected) o.selected = true;
    return o;
  },
};
for (const k of Object.keys(windowProps)) {
  Object.defineProperty(globalThis, k, { value: windowProps[k], writable: true, configurable: true, enumerable: k[0] >= 'a' });
}
globalThis.Image.prototype = HTMLImageElement.prototype;
globalThis.Option.prototype = HTMLOptionElement.prototype;

// What the user did through a control the window draws outside the page
// (the list of a select): the document already has the new state, the
// events are fired here. Not reachable by name.
Object.defineProperty(globalThis, Symbol.for('krate.user'), {
  value: {
    selectChanged(id) {
      const el = wrap(id);
      if (el === null || !el.isConnected) return;
      const input = new Event('input', { bubbles: true, composed: true });
      input._trusted = true;
      dispatch(el, input, true);
      const change = new Event('change', { bubbles: true });
      change._trusted = true;
      dispatch(el, change, true);
    },
    // An event about what an input method composes. The text of the field
    // changes between them, so each one is asked for on its own. 1 when a
    // listener prevented it.
    compose(id, type, data) {
      const el = wrap(id);
      if (el === null || !el.isConnected) return 0;
      const composing = composition === el;
      let ev;
      if (type === 'beforeinput' || type === 'input') {
        if (type === 'input') {
          stateOf(el).dirty = true;
        }
        const inputType = composing ? 'insertCompositionText' : 'insertText';
        const cancelable = type === 'beforeinput' && !composing;
        ev = new InputEvent(type, { bubbles: true, cancelable, composed: true, view: windowTarget, inputType, data, isComposing: composing });
      } else {
        if (type === 'compositionstart') composition = el;
        else if (type === 'compositionend') composition = null;
        ev = new CompositionEvent(type, { bubbles: true, cancelable: true, composed: true, view: windowTarget, data });
      }
      ev._trusted = true;
      return dispatch(el, ev, true) ? 0 : 1;
    },
  },
});

const windowGetters = {
  innerWidth: () => n.vp()[0],
  innerHeight: () => n.vp()[1],
  outerWidth: () => n.vp()[0],
  outerHeight: () => n.vp()[1],
  scrollX: () => n.vp()[2],
  scrollY: () => n.vp()[3],
  pageXOffset: () => n.vp()[2],
  pageYOffset: () => n.vp()[3],
  devicePixelRatio: () => n.vp()[4],
  screenX: () => 0,
  screenY: () => 0,
  screenLeft: () => 0,
  screenTop: () => 0,
  origin: () => locationOrigin(),
  event: () => undefined,
};
for (const k of Object.keys(windowGetters)) {
  Object.defineProperty(globalThis, k, { get: windowGetters[k], set() {}, configurable: true, enumerable: true });
}
Object.defineProperty(globalThis, 'location', {
  get: () => location,
  set: (v) => { navigateTo(String(v), false); },
  configurable: false,
  enumerable: true,
});
Object.defineProperty(documentTarget, 'location', {
  get: () => location,
  set: (v) => { navigateTo(String(v), false); },
  configurable: true,
  enumerable: true,
});
let onerror = null;
Object.defineProperty(globalThis, 'onerror', {
  get: () => onerror,
  set: (v) => {
    if (onerror !== null) windowTarget.removeEventListener('error', onerrorListener);
    onerror = typeof v === 'function' ? v : null;
    if (onerror !== null) windowTarget.addEventListener('error', onerrorListener);
  },
  configurable: true,
  enumerable: true,
});
function onerrorListener(ev) {
  if (onerror !== null && onerror.call(globalThis, ev.message, ev.filename, ev.lineno, ev.colno, ev.error) === true) ev.preventDefault();
}

return {
  ev: nativeEvent,
  user: userEvent,
  css: cssEvent,
  pump,
  frame,
  pending,
  fetch: fetchEvent,
  traverse,
  env(resized) {
    const hidden = n.pageHidden();
    if (hidden !== documentHidden) {
      documentHidden = hidden;
      dispatch(documentTarget, trusted(new Event('visibilitychange', { bubbles: true })), true);
    }
    environmentChanged(resized);
  },
  scrolled: viewportScrolled,
  boot,
  unload,
  unhandled,
  evalStart,
  stats: () => [table.size, docGroup.size, timers.size, fetches.size],
};
