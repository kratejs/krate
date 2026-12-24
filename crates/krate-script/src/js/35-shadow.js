// Shadow trees and custom elements. The tree is the document's: a shadow root
// is a node with no parent here, that its host names. A page with neither
// pays one comparison per mutation and per event.

class ShadowRoot extends DocumentFragment {
  constructor() {
    super();
    throw new TypeError('Illegal constructor');
  }
  get host() {
    return wrap(n.shadowHost(this[kId]), this);
  }
  get mode() {
    return n.shadowOpen(this[kId]) ? 'open' : 'closed';
  }
  get delegatesFocus() {
    return false;
  }
  get slotAssignment() {
    return 'named';
  }
  get activeElement() {
    const id = n.active();
    if (id < 0) return null;
    const found = retarget(wrap(id, this), this);
    return found.getRootNode() === this ? found : null;
  }
  elementFromPoint(x, y) {
    const found = wrap(n.fromPoint(Number(x), Number(y)), this);
    return found === null ? null : retarget(found, this);
  }
  getHTML() {
    return n.inner(this[kId]);
  }
}
// Constructed style sheets. A root, or the document, has those it adopts as
// one sheet of the renderer's, made anew when one of them changes.
const adopters = new WeakMap();

class CSSStyleSheet {
  #rules = [];
  #users = new Set();
  disabled = false;
  constructor() {
    adopters.set(this, this.#users);
  }
  get cssRules() {
    return this.#rules.map((cssText) => ({ cssText }));
  }
  get rules() {
    return this.cssRules;
  }
  #changed() {
    for (const apply of this.#users) apply();
  }
  replaceSync(text) {
    // As in browsers, a constructed sheet imports nothing.
    this.#rules = [String(text).replace(/@import[^;]*;/g, '')];
    this.#changed();
  }
  replace(text) {
    this.replaceSync(text);
    return Promise.resolve(this);
  }
  insertRule(rule, index = 0) {
    if (index < 0 || index > this.#rules.length) throw domError('IndexSizeError', "Failed to execute 'insertRule' on 'CSSStyleSheet': the index is past the end.");
    this.#rules.splice(index, 0, String(rule));
    this.#changed();
    return index;
  }
  deleteRule(index) {
    if (index < 0 || index >= this.#rules.length) throw domError('IndexSizeError', "Failed to execute 'deleteRule' on 'CSSStyleSheet': the index is past the end.");
    this.#rules.splice(index, 1);
    this.#changed();
  }
  get text() {
    return this.disabled ? '' : this.#rules.join('\n');
  }
}
globalThis.CSSStyleSheet = CSSStyleSheet;

function defineAdopted(proto, rootOf) {
  const state = new WeakMap();
  const of = (scope) => {
    let found = state.get(scope);
    if (found !== undefined) return found;
    const list = [];
    const apply = () => n.adoptStyles(rootOf(scope), list.map((sheet) => sheet.text).join('\n'));
    const changed = () => {
      for (const sheet of list) adopters.get(sheet).add(apply);
      apply();
    };
    // Pushing to the array adopts too.
    const view = new Proxy(list, {
      set(target, key, value) {
        target[key] = value;
        if (key !== 'length' || !target.includes(undefined)) changed();
        return true;
      },
    });
    found = { list, view, changed };
    state.set(scope, found);
    return found;
  };
  Object.defineProperty(proto, 'adoptedStyleSheets', {
    configurable: true,
    get() {
      return of(this).view;
    },
    set(sheets) {
      const next = Array.from(sheets);
      if (!next.every((sheet) => sheet instanceof CSSStyleSheet)) throw new TypeError("Failed to set the 'adoptedStyleSheets' property: the values must be constructed style sheets.");
      const entry = of(this);
      entry.list.splice(0, entry.list.length, ...next);
      entry.changed();
    },
  });
}
defineAdopted(ShadowRoot.prototype, (root) => root[kId]);
defineAdopted(Document.prototype, () => -1);

Object.defineProperty(ShadowRoot.prototype, 'innerHTML', Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML'));
globalThis.ShadowRoot = ShadowRoot;

// Every root made, for slotchange.
const shadowRoots = [];

const HOSTS = new Set(['article', 'aside', 'blockquote', 'body', 'div', 'footer', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'header', 'main', 'nav', 'p', 'section', 'span']);

Element.prototype.attachShadow = function attachShadow(init) {
  const mode = init !== null && typeof init === 'object' ? init.mode : undefined;
  if (mode !== 'open' && mode !== 'closed') throw new TypeError("Failed to execute 'attachShadow' on 'Element': the mode must be 'open' or 'closed'.");
  const local = this.localName;
  if (this.namespaceURI !== HTML_NS || (!HOSTS.has(local) && !customName(local))) throw domError('NotSupportedError', "Failed to execute 'attachShadow' on 'Element': This element does not support attachShadow");
  const id = n.attachShadow(this[kId], mode === 'open' ? 1 : 0);
  if (id < 0) throw domError('NotSupportedError', "Failed to execute 'attachShadow' on 'Element': Shadow root cannot be created on a host which already hosts a shadow tree.");
  shadowCount++;
  reactions++;
  const root = wrap(id, this);
  shadowRoots.push(new WeakRef(root));
  return root;
};

Object.defineProperty(Element.prototype, 'shadowRoot', {
  configurable: true,
  get() {
    const id = n.shadowRoot(this[kId]);
    return id >= 0 && n.shadowOpen(id) ? wrap(id, this) : null;
  },
});

function assignedSlotOf(node) {
  const id = n.assignedSlot(node[kId]);
  if (id < 0) return null;
  const slot = wrap(id, node);
  const root = slot.getRootNode();
  return root.mode === 'open' ? slot : null;
}
for (const proto of [Element.prototype, Text.prototype]) {
  Object.defineProperty(proto, 'assignedSlot', {
    configurable: true,
    get() {
      return assignedSlotOf(this);
    },
  });
}

function assigned(slot, flatten, out) {
  let nodes = wrapAll(n.assigned(slot[kId]), slot);
  if (flatten) {
    if (!(slot.getRootNode() instanceof ShadowRoot)) return out;
    if (nodes.length === 0) nodes = [...slot.childNodes].filter((c) => c.nodeType === 1 || c.nodeType === 3);
    for (const node of nodes) {
      if (node[kLocal] === 'slot' && node.getRootNode() instanceof ShadowRoot) assigned(node, true, out);
      else out.push(node);
    }
    return out;
  }
  out.push(...nodes);
  return out;
}
HTMLSlotElement.prototype.assignedNodes = function assignedNodes(options) {
  return assigned(this, !!(options && options.flatten), []);
};
HTMLSlotElement.prototype.assignedElements = function assignedElements(options) {
  return assigned(this, !!(options && options.flatten), []).filter((node) => node.nodeType === 1);
};

// The node of `a`'s ancestors and hosts that `b` can see.
function retarget(a, b) {
  for (;;) {
    const root = a.getRootNode();
    if (!(root instanceof ShadowRoot)) return a;
    for (let at = b; at !== null; at = at.parentNode || (at instanceof ShadowRoot ? at.host : null)) {
      if (at === root) return a;
    }
    a = root.host;
  }
}

const COMPOSED = new Set(
  'click dblclick auxclick contextmenu mousedown mouseup mousemove mouseover mouseout mouseenter mouseleave pointerdown pointerup pointermove pointerover pointerout pointerenter pointerleave pointercancel gotpointercapture lostpointercapture wheel keydown keyup keypress beforeinput input compositionstart compositionupdate compositionend focus blur focusin focusout touchstart touchend touchmove touchcancel dragstart drag dragenter dragleave dragover drop dragend copy cut paste'.split(' '),
);

// The nodes of a path that a listener on `current` may see: not those in a
// closed tree it is not in.
function visiblePath(path, current) {
  const around = new Set();
  for (let at = current; at !== null && at !== undefined && at.nodeType !== undefined; at = at.parentNode || (at instanceof ShadowRoot ? at.host : null)) around.add(at);
  return path.filter((item) => {
    for (let at = item; at.nodeType !== undefined; ) {
      const root = at.getRootNode();
      if (!(root instanceof ShadowRoot)) return true;
      if (root.mode === 'closed' && !around.has(root)) return false;
      at = root.host;
    }
    return true;
  });
}

// Dispatch with shadow trees about: the path goes through slots and from a
// root to its host, and each listener sees the target as its tree may.
function shadowDispatch(target, ev, checkpoint) {
  if (ev._trusted && COMPOSED.has(ev._type)) ev._composed = true;
  const path = [target];
  const targets = [target];
  let adjusted = target;
  const home = target.getRootNode();
  let at = target;
  for (;;) {
    let next = null;
    if (at instanceof ShadowRoot) {
      if (!ev._composed && at === home) break;
      next = at.host;
      if (adjusted.getRootNode() === at) adjusted = next;
    } else {
      const slot = at.nodeType === 1 || at.nodeType === 3 ? n.assignedSlot(at[kId]) : -1;
      next = slot >= 0 ? wrap(slot, at) : at.parentNode;
    }
    if (next === null) break;
    at = next;
    path.push(at);
    targets.push(adjusted);
  }
  if (at === documentTarget && ev._type !== 'load') {
    path.push(windowTarget);
    targets.push(adjusted);
  }
  ev._dispatching = true;
  ev._path = path;
  ev._shadow = true;
  ev._stop = false;
  ev._stopNow = false;
  const call = (i, phase, only) => {
    ev._target = targets[i];
    invoke(path[i], ev, phase, checkpoint, only);
  };
  try {
    // At a target and at the hosts that stand for it, the capture listeners
    // run on the way down and the others on the way up.
    for (let i = path.length - 1; i >= 0 && !ev._stop; i--) {
      if (path[i] === targets[i]) call(i, AT_TARGET, 0);
      else call(i, CAPTURING);
    }
    for (let i = 0; i < path.length && !ev._stop; i++) {
      if (path[i] === targets[i]) call(i, AT_TARGET, 1);
      else if (ev._bubbles) call(i, BUBBLING);
    }
  } finally {
    ev._dispatching = false;
    ev._phase = NONE;
    ev._current = null;
    ev._path = null;
    ev._shadow = false;
    // Nothing from inside a tree stays in the event.
    const last = targets[targets.length - 1];
    ev._target = home instanceof ShadowRoot && last === target ? null : last;
  }
  return !ev.defaultPrevented;
}

// slotchange: after mutations, the slots whose nodes changed.
let slotsQueued = false;
const slotLists = new WeakMap();
function slotsChanged() {
  if (slotsQueued) return;
  slotsQueued = true;
  queueMicrotask(() => {
    slotsQueued = false;
    const changed = [];
    for (let i = 0; i < shadowRoots.length; i++) {
      const root = shadowRoots[i].deref();
      if (root === undefined) {
        shadowRoots.splice(i--, 1);
        continue;
      }
      for (const slot of root.querySelectorAll('slot')) {
        const now = n.assigned(slot[kId]).join(',');
        if ((slotLists.get(slot) || '') !== now) {
          slotLists.set(slot, now);
          changed.push(slot);
        }
      }
    }
    for (const slot of changed) scriptDispatch(slot, trusted(new Event('slotchange', { bubbles: true })));
  });
}

// Custom elements.
const definitions = new Map();
const definedNames = new Map();
const whenDefinedWaits = new Map();
const constructing = [];
const kUpgraded = Symbol('upgraded');
const RESERVED = new Set(['annotation-xml', 'color-profile', 'font-face', 'font-face-src', 'font-face-uri', 'font-face-format', 'font-face-name', 'missing-glyph']);

function customName(name) {
  return /^[a-z][^A-Z\s/>\0]*-[^A-Z\s/>\0]*$/.test(name) && !RESERVED.has(name);
}

function react(el, callback, args) {
  if (typeof callback !== 'function') return;
  try {
    callback.apply(el, args);
  } catch (e) {
    reportError(e);
  }
}

// What `super()` of a custom element gives: the element being upgraded, or a
// new one.
function constructCustom(target) {
  const name = definedNames.get(target);
  if (name === undefined) throw new TypeError('Illegal constructor');
  let el = constructing.length > 0 ? constructing[constructing.length - 1] : null;
  if (el !== null && el.localName === name) {
    constructing[constructing.length - 1] = null;
  } else {
    el = wrap(n.createElement(1, name));
    el[kUpgraded] = definitions.get(name);
    n.setDefined(el[kId]);
  }
  Object.setPrototypeOf(el, target.prototype);
  return el;
}

function upgrade(el) {
  const def = definitions.get(el[kLocal]);
  if (def === undefined || el[kNs] !== 1) return;
  if (el[kUpgraded] !== undefined) return;
  el[kUpgraded] = def;
  constructing.push(el);
  try {
    void new def.ctor();
  } catch (e) {
    reportError(e);
    return;
  } finally {
    constructing.pop();
  }
  n.setDefined(el[kId]);
  for (const name of def.observed) {
    const value = n.attr(el[kId], name);
    if (value !== undefined) react(el, def.changed, [name, null, value, null]);
  }
}

// The custom elements in a tree, and in the shadow trees in it.
function customsIn(id) {
  return definitions.size > 0 ? wrapAll(n.customs(id), documentTarget) : [];
}

function customsInserted(id) {
  for (const el of customsIn(id)) {
    if (!el.isConnected) continue;
    upgrade(el);
    const def = el[kUpgraded];
    if (def !== undefined && el.isConnected) react(el, def.connected, []);
  }
}

// The connected custom elements in a tree that is about to go.
function customsLeaving(node) {
  return node.isConnected ? customsIn(node[kId]).filter((el) => el[kUpgraded] !== undefined) : [];
}

function customsRemoved(list) {
  for (const el of list) react(el, el[kUpgraded].disconnected, []);
}

function customAttribute(el, name, old, value) {
  const def = el[kUpgraded];
  if (def !== undefined && def.observed.includes(name)) react(el, def.changed, [name, old, value, null]);
}

class CustomElementRegistry {
  define(name, ctor, options) {
    name = String(name);
    if (typeof ctor !== 'function') throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': the constructor is not a function.");
    if (!customName(name)) throw domError('SyntaxError', `Failed to execute 'define' on 'CustomElementRegistry': "${name}" is not a valid custom element name`);
    if (definitions.has(name) || definedNames.has(ctor) || (options && options.extends)) throw domError('NotSupportedError', `Failed to execute 'define' on 'CustomElementRegistry': "${name}" has already been used or is not supported`);
    const proto = ctor.prototype;
    const changed = proto.attributeChangedCallback;
    const def = {
      name,
      ctor,
      changed,
      connected: proto.connectedCallback,
      disconnected: proto.disconnectedCallback,
      observed: typeof changed === 'function' ? Array.from(ctor.observedAttributes || [], String) : [],
    };
    definitions.set(name, def);
    definedNames.set(ctor, name);
    reactions++;
    customCount++;
    for (const el of wrapAll(n.customs(mainDocId), documentTarget)) {
      if (el.localName !== name) continue;
      upgrade(el);
      if (el[kUpgraded] !== undefined) react(el, def.connected, []);
    }
    const wait = whenDefinedWaits.get(name);
    if (wait !== undefined) {
      whenDefinedWaits.delete(name);
      wait.resolve(ctor);
    }
  }
  get(name) {
    const def = definitions.get(String(name));
    return def === undefined ? undefined : def.ctor;
  }
  getName(ctor) {
    const name = definedNames.get(ctor);
    return name === undefined ? null : name;
  }
  whenDefined(name) {
    name = String(name);
    if (!customName(name)) return Promise.reject(domError('SyntaxError', `"${name}" is not a valid custom element name`));
    const def = definitions.get(name);
    if (def !== undefined) return Promise.resolve(def.ctor);
    let wait = whenDefinedWaits.get(name);
    if (wait === undefined) {
      wait = {};
      wait.promise = new Promise((resolve) => (wait.resolve = resolve));
      whenDefinedWaits.set(name, wait);
    }
    return wait.promise;
  }
  upgrade(root) {
    for (const el of customsIn(root[kId])) upgrade(el);
  }
}
globalThis.CustomElementRegistry = CustomElementRegistry;
globalThis.customElements = new CustomElementRegistry();

// Roots the page declared in its markup.
shadowCount = n.shadows();
reactions += shadowCount;
