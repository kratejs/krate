// Nodes. A wrapper holds the node id under kId; every method goes to a
// native with that number.

const HTML_NS = 'http://www.w3.org/1999/xhtml';
const SVG_NS = 'http://www.w3.org/2000/svg';
const MATHML_NS = 'http://www.w3.org/1998/Math/MathML';
const NAMESPACES = [null, HTML_NS, SVG_NS, MATHML_NS, 'http://www.w3.org/1999/xlink', 'http://www.w3.org/XML/1998/namespace', 'http://www.w3.org/2000/xmlns/'];

let mainDocId = -1;
const elementClasses = new Map();
const svgClasses = new Map();
let SVGProto = null;
let HTMLUnknownProto = null;

// The wrapper of a node. All live wrappers of one tree share a group (a Set
// that holds them), and each wrapper holds its group: reaching one wrapper
// keeps every wrapper of its tree, as reaching one node of a DOM tree keeps
// the tree. The document's group is rooted in the prelude.
function wrap(id, from) {
  if (id < 0) return null;
  const r = table.get(id);
  if (r !== undefined) {
    const w = r.deref();
    if (w !== undefined) return w;
  }
  return make(id, from !== undefined && from !== null ? from[kGroup] : undefined);
}

function make(id, group) {
  const k = n.track(id);
  let proto;
  switch (k[0]) {
    case 1: {
      const ns = k[2];
      if (ns === 1) proto = elementClasses.get(k[1]) || (k[1].includes('-') ? HTMLElement.prototype : HTMLUnknownProto);
      else if (ns === 2) proto = svgClasses.get(k[1]) || SVGProto;
      else proto = Element.prototype;
      break;
    }
    case 3:
      proto = Text.prototype;
      break;
    case 8:
      proto = Comment.prototype;
      break;
    case 11:
      proto = k[1] === '#shadow' ? ShadowRoot.prototype : DocumentFragment.prototype;
      break;
    case 9:
      proto = Document.prototype;
      break;
    default:
      proto = Node.prototype;
  }
  const w = Object.create(proto);
  w[kId] = id;
  if (k[0] === 1) {
    w[kLocal] = k[1];
    w[kNs] = k[2];
  }
  if (k[3] === 1) group = docGroup;
  else if (group === undefined) group = new Set();
  w[kGroup] = group;
  group.add(w);
  table.set(id, new WeakRef(w));
  registry.register(w, id);
  return w;
}

// Moves the wrappers of the given nodes into another group.
function regroup(ids, group) {
  for (let i = 0; i < ids.length; i++) {
    const r = table.get(ids[i]);
    const w = r !== undefined ? r.deref() : undefined;
    if (w === undefined) continue;
    const old = w[kGroup];
    if (old === group) continue;
    old.delete(w);
    group.add(w);
    w[kGroup] = group;
  }
}

// The result of a removal: runs of ids, each led by -1, one per subtree
// that left its tree with live wrappers. Each becomes a tree of its own.
function regroupRemoved(runs) {
  if (typeof runs === 'number') return;
  let group = null;
  for (let i = 0; i < runs.length; i++) {
    const id = runs[i];
    if (id === -1) {
      group = new Set();
      continue;
    }
    const r = table.get(id);
    const w = r !== undefined ? r.deref() : undefined;
    if (w === undefined) continue;
    w[kGroup].delete(w);
    group.add(w);
    w[kGroup] = group;
  }
}

function checkNode(v, what) {
  if (v === null || v === undefined || v[kId] === undefined) {
    throw new TypeError(`Failed to execute '${what}' on 'Node': parameter 1 is not of type 'Node'.`);
  }
  return v;
}

function mutationError(code) {
  if (code === -1) return domError('HierarchyRequestError', 'The new child element contains the parent.');
  if (code === -2) return domError('NotFoundError', 'The node before which the new node is to be inserted is not a child of this node.');
  if (code === -3) return domError('HierarchyRequestError', 'This node type does not support this method.');
  return domError('NotFoundError', 'The node to be removed is not a child of this node.');
}

// MutationObserver bookkeeping. `moCount` keeps the cost at one comparison
// per mutation while nothing observes.
let moCount = 0;
const moPending = new Set();
let moScheduled = false;
const kObservers = Symbol('observers');

function moQueue(target, record) {
  let node = target;
  let direct = true;
  while (node !== null) {
    const regs = node[kObservers];
    if (regs !== undefined) {
      for (const reg of regs) {
        const o = reg.options;
        if (!direct && !o.subtree) continue;
        if (record.type === 'childList' && !o.childList) continue;
        if (record.type === 'attributes') {
          if (!o.attributes) continue;
          if (o.attributeFilter && !o.attributeFilter.includes(record.attributeName)) continue;
        }
        if (record.type === 'characterData' && !o.characterData) continue;
        const copy = Object.assign({}, record);
        if (record.type === 'attributes' && !o.attributeOldValue) copy.oldValue = null;
        if (record.type === 'characterData' && !o.characterDataOldValue) copy.oldValue = null;
        reg.observer._records.push(copy);
        moPending.add(reg.observer);
      }
    }
    node = node.parentNode;
    direct = false;
  }
  if (moPending.size > 0 && !moScheduled) {
    moScheduled = true;
    queueMicrotask(moDeliver);
  }
}

function moDeliver() {
  moScheduled = false;
  const observers = [...moPending];
  moPending.clear();
  for (const o of observers) {
    const records = o._records.splice(0);
    if (records.length === 0) continue;
    try {
      o._callback.call(o, records, o);
    } catch (e) {
      reportError(e);
    }
  }
}

function moRecord(type, target, extra) {
  return Object.assign(
    {
      type,
      target,
      addedNodes: [],
      removedNodes: [],
      previousSibling: null,
      nextSibling: null,
      attributeName: null,
      attributeNamespace: null,
      oldValue: null,
    },
    extra
  );
}

class MutationObserver {
  constructor(callback) {
    if (typeof callback !== 'function') throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'.");
    this._callback = callback;
    this._records = [];
    this._nodes = new Set();
  }
  observe(target, options) {
    checkNode(target, 'observe');
    const o = Object.assign({}, options);
    if (o.attributeOldValue || o.attributeFilter) if (o.attributes === undefined) o.attributes = true;
    if (o.characterDataOldValue && o.characterData === undefined) o.characterData = true;
    if (!o.childList && !o.attributes && !o.characterData) {
      throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
    }
    let regs = target[kObservers];
    if (regs === undefined) Object.defineProperty(target, kObservers, { value: (regs = []), writable: true });
    const existing = regs.find((r) => r.observer === this);
    if (existing) existing.options = o;
    else {
      regs.push({ observer: this, options: o });
      moCount++;
    }
    this._nodes.add(target);
  }
  disconnect() {
    for (const node of this._nodes) {
      const regs = node[kObservers];
      if (regs === undefined) continue;
      const i = regs.findIndex((r) => r.observer === this);
      if (i >= 0) {
        regs.splice(i, 1);
        moCount--;
      }
    }
    this._nodes.clear();
    this._records.length = 0;
    moPending.delete(this);
  }
  takeRecords() {
    return this._records.splice(0);
  }
}

// A script element starts when it is inserted into the document.
let pendingScripts = 0;
function afterInsert(node) {
  if (pendingScripts === 0) return;
  if (!node.isConnected) return;
  if (node.nodeType !== 1) return;
  const list = node.localName === 'script' ? [node] : node.querySelectorAll('script');
  for (const s of list) startScript(s);
}

// Collections.

const indexProp = (p) => {
  if (typeof p !== 'string') return -1;
  const c = p.charCodeAt(0);
  if (c < 48 || c > 57) return -1;
  const i = Number(p);
  return Number.isInteger(i) && i >= 0 && String(i) === p ? i : -1;
};

const liveHandler = {
  get(target, p, receiver) {
    const i = indexProp(p);
    if (i >= 0) return target.item(i) || undefined;
    return Reflect.get(target, p, target);
  },
  has(target, p) {
    const i = indexProp(p);
    if (i >= 0) return i < target.length;
    return p in target;
  },
  ownKeys(target) {
    const keys = [];
    const len = target.length;
    for (let i = 0; i < len; i++) keys.push(String(i));
    return keys;
  },
  getOwnPropertyDescriptor(target, p) {
    const i = indexProp(p);
    if (i >= 0 && i < target.length) return { value: target.item(i), enumerable: true, configurable: true, writable: false };
    return undefined;
  },
};

class NodeList {
  item(i) {
    return this._get(i);
  }
  get length() {
    return this._len();
  }
  forEach(fn, thisArg) {
    const all = this._all();
    for (let i = 0; i < all.length; i++) fn.call(thisArg, all[i], i, this);
  }
  keys() {
    return this._all().keys();
  }
  values() {
    return this._all().values();
  }
  entries() {
    return this._all().entries();
  }
  [Symbol.iterator]() {
    return this._all().values();
  }
}
class HTMLCollection {
  item(i) {
    return this._get(i);
  }
  get length() {
    return this._len();
  }
  namedItem(name) {
    for (const el of this._all()) if (el.id === name || el.getAttribute('name') === name) return el;
    return null;
  }
  [Symbol.iterator]() {
    return this._all().values();
  }
}

// A live list over a function that computes it. `get` and `len` answer without
// making all of it: a page goes through the children of a node by number.
function liveList(proto, all, get, len) {
  const list = Object.create(proto);
  list._all = all;
  list._get = get || ((i) => all()[i] || null);
  list._len = len || (() => all().length);
  return new Proxy(list, liveHandler);
}

// A static list: the result of querySelectorAll.
function staticList(nodes) {
  const list = Object.create(NodeList.prototype);
  list._all = () => nodes;
  list._get = (i) => nodes[i] || null;
  list._len = () => nodes.length;
  for (let i = 0; i < nodes.length; i++) list[i] = nodes[i];
  return list;
}

function wrapAll(ids, from) {
  const out = new Array(ids.length);
  for (let i = 0; i < ids.length; i++) out[i] = wrap(ids[i], from);
  return out;
}

function selectorError(sel, method) {
  return domError('SyntaxError', `Failed to execute '${method}' on 'Element': '${sel}' is not a valid selector.`);
}

// Turns the arguments of append/prepend/before/after into one node.
function nodesOf(args, owner) {
  if (args.length === 1) {
    const a = args[0];
    return a !== null && a !== undefined && a[kId] !== undefined ? a : documentTarget.createTextNode(String(a));
  }
  const frag = documentTarget.createDocumentFragment();
  for (const a of args) frag.appendChild(a !== null && a !== undefined && a[kId] !== undefined ? a : documentTarget.createTextNode(String(a)));
  return frag;
}

class Node extends EventTarget {
  get nodeType() {
    return n.kind(this[kId])[0];
  }
  get nodeName() {
    return '';
  }
  get nodeValue() {
    return null;
  }
  set nodeValue(v) {}
  get parentNode() {
    return wrap(n.parent(this[kId]), this);
  }
  get parentElement() {
    const p = wrap(n.parent(this[kId]), this);
    return p !== null && p.nodeType === 1 ? p : null;
  }
  get firstChild() {
    return wrap(n.first(this[kId]), this);
  }
  get lastChild() {
    return wrap(n.last(this[kId]), this);
  }
  get nextSibling() {
    return wrap(n.next(this[kId]), this);
  }
  get previousSibling() {
    return wrap(n.prev(this[kId]), this);
  }
  get childNodes() {
    let s = this[kState];
    if (s === undefined) s = this[kState] = {};
    if (s.childNodes === undefined) s.childNodes = liveList(NodeList.prototype, () => wrapAll(n.kids(this[kId]), this), (i) => wrap(n.kid(this[kId], Number(i) || 0), this), () => n.kidCount(this[kId]));
    return s.childNodes;
  }
  hasChildNodes() {
    return n.first(this[kId]) >= 0;
  }
  get isConnected() {
    return n.connected(this[kId]) === 1;
  }
  get ownerDocument() {
    return documentTarget;
  }
  get baseURI() {
    return documentTarget.baseURI;
  }
  getRootNode(options) {
    let node = this;
    for (let p = node.parentNode; p !== null; p = p.parentNode) node = p;
    if (options && options.composed && shadowCount > 0 && node instanceof ShadowRoot) return node.host.getRootNode(options);
    return node;
  }
  contains(other) {
    if (other === null || other === undefined) return false;
    return n.contains(this[kId], checkNode(other, 'contains')[kId]) === 1;
  }
  compareDocumentPosition(other) {
    return n.compare(this[kId], checkNode(other, 'compareDocumentPosition')[kId]);
  }
  isSameNode(other) {
    return this === other;
  }
  isEqualNode(other) {
    if (other === null || other === undefined || other.nodeType !== this.nodeType) return false;
    if (this.nodeType === 1) return this.outerHTML === other.outerHTML;
    if (this.nodeType === 3 || this.nodeType === 8) return this.data === other.data;
    return this.textContent === other.textContent;
  }
  get textContent() {
    return n.text(this[kId]);
  }
  set textContent(v) {
    const text = v === null || v === undefined ? '' : String(v);
    if (moCount > 0) return replaceAll(this, text === '' ? null : documentTarget.createTextNode(text));
    const left = customCount > 0 ? customsLeaving(this).filter((el) => el !== this) : null;
    regroupRemoved(n.setText(this[kId], text));
    if (left !== null) customsRemoved(left);
    if (shadowCount > 0) slotsChanged();
  }
  insertBefore(node, ref) {
    checkNode(node, 'insertBefore');
    if (ref === undefined) throw new TypeError("Failed to execute 'insertBefore' on 'Node': 2 arguments required, but only 1 present.");
    return insertNode(this, node, ref === null ? null : checkNode(ref, 'insertBefore'));
  }
  appendChild(node) {
    return insertNode(this, checkNode(node, 'appendChild'), null);
  }
  removeChild(child) {
    checkNode(child, 'removeChild');
    if (n.parent(child[kId]) !== this[kId]) throw mutationError(-4);
    removeNode(child);
    return child;
  }
  replaceChild(node, old) {
    checkNode(node, 'replaceChild');
    checkNode(old, 'replaceChild');
    if (n.parent(old[kId]) !== this[kId]) throw mutationError(-4);
    if (node === old) return old;
    let next = old.nextSibling;
    if (next === node) next = node.nextSibling;
    removeNode(old);
    insertNode(this, node, next);
    return old;
  }
  cloneNode(deep) {
    return wrap(n.clone(this[kId], deep ? 1 : 0));
  }
  normalize() {
    let child = this.firstChild;
    while (child !== null) {
      const next = child.nextSibling;
      if (child.nodeType === 3) {
        if (child.data === '') removeNode(child);
        else if (next !== null && next.nodeType === 3) {
          const at = child.length;
          child.appendData(next.data);
          n.mergePlaces(next[kId], child[kId], at);
          removeNode(next);
          continue;
        }
      } else if (child.nodeType === 1) child.normalize();
      child = next;
    }
  }
  lookupNamespaceURI() {
    return null;
  }
  isDefaultNamespace(ns) {
    return ns === HTML_NS;
  }
}
for (const [k, v] of Object.entries({
  ELEMENT_NODE: 1,
  ATTRIBUTE_NODE: 2,
  TEXT_NODE: 3,
  CDATA_SECTION_NODE: 4,
  PROCESSING_INSTRUCTION_NODE: 7,
  COMMENT_NODE: 8,
  DOCUMENT_NODE: 9,
  DOCUMENT_TYPE_NODE: 10,
  DOCUMENT_FRAGMENT_NODE: 11,
  DOCUMENT_POSITION_DISCONNECTED: 1,
  DOCUMENT_POSITION_PRECEDING: 2,
  DOCUMENT_POSITION_FOLLOWING: 4,
  DOCUMENT_POSITION_CONTAINS: 8,
  DOCUMENT_POSITION_CONTAINED_BY: 16,
  DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32,
})) {
  Object.defineProperty(Node, k, { value: v, enumerable: true });
  Object.defineProperty(Node.prototype, k, { value: v, enumerable: true });
}

function insertNode(parent, node, ref) {
  const pid = parent[kId];
  const rid = ref === null ? -1 : ref[kId];
  const isFrag = node.nodeType === 11;
  let record = null;
  if (moCount > 0) {
    const added = isFrag ? [...node.childNodes] : [node];
    const oldParent = isFrag ? null : node.parentNode;
    if (oldParent !== null) {
      moQueue(oldParent, moRecord('childList', oldParent, { removedNodes: [node], previousSibling: node.previousSibling, nextSibling: node.nextSibling }));
    }
    record = moRecord('childList', parent, { addedNodes: added, nextSibling: ref, previousSibling: ref === null ? parent.lastChild : ref.previousSibling });
  }
  let moved = null;
  let left = null;
  if (reactions > 0) {
    moved = isFrag ? [...node.childNodes] : [node];
    left = isFrag || customCount === 0 ? null : customsLeaving(node);
  }
  const r = isFrag ? n.insertFrag(pid, node[kId], rid) : n.insert(pid, node[kId], rid);
  if (typeof r !== 'number') regroup(r, parent[kGroup]);
  else if (r < 0) throw mutationError(r);
  if (moved !== null) {
    if (left !== null) customsRemoved(left);
    if (customCount > 0) for (const c of moved) if (c.nodeType === 1) customsInserted(c[kId]);
    if (shadowCount > 0) slotsChanged();
  }
  if (record !== null && record.addedNodes.length > 0) moQueue(parent, record);
  if (pendingScripts > 0) {
    if (isFrag) for (const c of parent.querySelectorAll('script')) startScript(c);
    else afterInsert(node);
  }
  if (!isFrag && node[kLocal] === 'link') linkInserted(node);
  return node;
}

// The text control that has the focus, whose change is told when it goes.
let changing = null;

function removeNode(node) {
  if (changing !== null && (node === changing || node.contains(changing))) tellChange(changing);
  if (moCount > 0) {
    const parent = node.parentNode;
    if (parent !== null) {
      moQueue(parent, moRecord('childList', parent, { removedNodes: [node], previousSibling: node.previousSibling, nextSibling: node.nextSibling }));
    }
  }
  const left = customCount > 0 ? customsLeaving(node) : null;
  regroupRemoved(n.remove(node[kId]));
  if (left !== null) customsRemoved(left);
  if (shadowCount > 0) slotsChanged();
}

// Replaces all children of a node with one node (or none).
function replaceAll(parent, node) {
  if (moCount > 0) {
    const removed = [...parent.childNodes];
    if (removed.length > 0) moQueue(parent, moRecord('childList', parent, { removedNodes: removed }));
  }
  const left = customCount > 0 ? customsLeaving(parent).filter((el) => el !== parent) : null;
  regroupRemoved(n.removeKids(parent[kId]));
  if (left !== null) customsRemoved(left);
  if (shadowCount > 0) slotsChanged();
  if (node !== null) insertNode(parent, node, null);
}

class CharacterData extends Node {
  get data() {
    return n.data(this[kId]);
  }
  set data(v) {
    const text = v === null ? '' : String(v);
    if (moCount > 0) moQueue(this, moRecord('characterData', this, { oldValue: n.data(this[kId]) }));
    n.setData(this[kId], text);
  }
  get nodeValue() {
    return n.data(this[kId]);
  }
  set nodeValue(v) {
    this.data = v;
  }
  get textContent() {
    return n.data(this[kId]);
  }
  set textContent(v) {
    this.data = v === null || v === undefined ? '' : v;
  }
  get length() {
    return n.data(this[kId]).length;
  }
  appendData(s) {
    this.replaceData(this.length, 0, s);
  }
  deleteData(offset, count) {
    this.replaceData(offset, count, '');
  }
  insertData(offset, s) {
    this.replaceData(offset, 0, s);
  }
  replaceData(offset, count, s) {
    offset >>>= 0;
    const old = n.data(this[kId]);
    if (offset > old.length) throw domError('IndexSizeError', `The offset ${offset} is greater than the node's length (${old.length}).`);
    if (moCount > 0) moQueue(this, moRecord('characterData', this, { oldValue: old }));
    n.replaceText(this[kId], offset, count >>> 0, String(s));
  }
  substringData(offset, count) {
    return this.data.substr(offset, count);
  }
  get nextElementSibling() {
    return wrap(n.nextEl(this[kId]), this);
  }
  get previousElementSibling() {
    return wrap(n.prevEl(this[kId]), this);
  }
  remove() {
    if (n.parent(this[kId]) >= 0) removeNode(this);
  }
  before(...nodes) {
    const p = this.parentNode;
    if (p !== null) insertNode(p, nodesOf(nodes), this);
  }
  after(...nodes) {
    const p = this.parentNode;
    if (p !== null) insertNode(p, nodesOf(nodes), this.nextSibling);
  }
  replaceWith(...nodes) {
    const p = this.parentNode;
    if (p === null) return;
    const next = this.nextSibling;
    const node = nodesOf(nodes);
    removeNode(this);
    insertNode(p, node, next !== null && next.parentNode === p ? next : null);
  }
}

class Text extends CharacterData {
  constructor(data = '') {
    super();
    return documentTarget.createTextNode(data);
  }
  get nodeType() {
    return 3;
  }
  get nodeName() {
    return '#text';
  }
  get wholeText() {
    let s = this.data;
    for (let p = this.previousSibling; p !== null && p.nodeType === 3; p = p.previousSibling) s = p.data + s;
    for (let p = this.nextSibling; p !== null && p.nodeType === 3; p = p.nextSibling) s += p.data;
    return s;
  }
  splitText(offset) {
    const d = this.data;
    if (offset > d.length) throw domError('IndexSizeError', `The offset ${offset} is larger than the Text node's length.`);
    const rest = documentTarget.createTextNode(d.slice(offset));
    const p = this.parentNode;
    if (p !== null) {
      insertNode(p, rest, this.nextSibling);
      n.splitPlaces(this[kId], offset, rest[kId]);
    }
    this.replaceData(offset, d.length - offset, '');
    return rest;
  }
}

class Comment extends CharacterData {
  constructor(data = '') {
    super();
    return documentTarget.createComment(data);
  }
  get nodeType() {
    return 8;
  }
  get nodeName() {
    return '#comment';
  }
}

// The members elements, documents and fragments share.
const ParentNode = {
  get children() {
    let s = this[kState];
    if (s === undefined) s = this[kState] = {};
    if (s.children === undefined) s.children = liveList(HTMLCollection.prototype, () => wrapAll(n.elKids(this[kId]), this), (i) => wrap(n.elKid(this[kId], Number(i) || 0), this), () => n.elKidCount(this[kId]));
    return s.children;
  },
  get firstElementChild() {
    return wrap(n.firstEl(this[kId]), this);
  },
  get lastElementChild() {
    return wrap(n.lastEl(this[kId]), this);
  },
  get childElementCount() {
    return n.elKidCount(this[kId]);
  },
  append(...nodes) {
    if (nodes.length > 0) insertNode(this, nodesOf(nodes), null);
  },
  prepend(...nodes) {
    if (nodes.length > 0) insertNode(this, nodesOf(nodes), this.firstChild);
  },
  replaceChildren(...nodes) {
    replaceAll(this, nodes.length > 0 ? nodesOf(nodes) : null);
  },
  // A move that keeps the state of the moved subtree: here, the focus.
  moveBefore(node, ref) {
    checkNode(node, 'moveBefore');
    const active = n.active();
    insertNode(this, node, ref === null || ref === undefined ? null : ref);
    if (active >= 0 && n.active() !== active) n.refocus(active);
  },
  querySelector(sel) {
    const id = n.q(this[kId], String(sel));
    if (id === -2) throw selectorError(sel, 'querySelector');
    return wrap(id, this);
  },
  querySelectorAll(sel) {
    const ids = n.qa(this[kId], String(sel));
    if (ids === undefined) throw selectorError(sel, 'querySelectorAll');
    return staticList(wrapAll(ids, this));
  },
};
function mixin(proto, source) {
  Object.defineProperties(proto, Object.getOwnPropertyDescriptors(source));
}

// Animations from script keep their time and tell their end; the frames
// between are not drawn.
const animations = new WeakMap();

class Animation extends EventTarget {
  #element;
  #timer;
  #resolve;
  #reject;
  constructor(element, timing) {
    super();
    this.#element = element;
    this.playState = 'running';
    this.currentTime = 0;
    this.onfinish = null;
    this.oncancel = null;
    this.finished = new Promise((resolve, reject) => {
      this.#resolve = resolve;
      this.#reject = reject;
    });
    this.finished.catch(() => {});
    this.ready = Promise.resolve(this);
    const options = typeof timing === 'number' ? { duration: timing } : timing || {};
    const active = (Number(options.duration) || 0) * (options.iterations === undefined ? 1 : options.iterations);
    this.duration = (Number(options.delay) || 0) + active;
    if (this.duration !== Infinity) this.#timer = setTimeout(() => this.finish(), this.duration);
  }
  #end(state, type) {
    clearTimeout(this.#timer);
    this.playState = state;
    animations.get(this.#element).delete(this);
    const event = new Event(type);
    if (typeof this['on' + type] === 'function') this['on' + type](event);
    this.dispatchEvent(event);
  }
  finish() {
    if (this.playState === 'finished' || this.playState === 'idle') return;
    this.currentTime = this.duration;
    this.#resolve(this);
    this.#end('finished', 'finish');
  }
  cancel() {
    if (this.playState === 'idle') return;
    this.currentTime = null;
    this.#reject(domError('AbortError', 'The user aborted a request.'));
    this.#end('idle', 'cancel');
  }
  play() {}
  pause() {}
}
globalThis.Animation = Animation;

class DocumentFragment extends Node {
  constructor() {
    super();
    return documentTarget.createDocumentFragment();
  }
  get nodeType() {
    return 11;
  }
  get nodeName() {
    return '#document-fragment';
  }
  getElementById(id) {
    return this.querySelector(`#${CSS.escape(String(id))}`);
  }
}
mixin(DocumentFragment.prototype, ParentNode);

class Attr {
  constructor(owner, name, value) {
    this.ownerElement = owner;
    this.name = name;
    this.localName = name.includes(':') ? name.slice(name.indexOf(':') + 1) : name;
    this.nodeName = name;
    this._value = value;
    this.namespaceURI = null;
    this.prefix = null;
    this.specified = true;
  }
  get value() {
    return this._value;
  }
  set value(v) {
    this._value = String(v);
    if (this.ownerElement) this.ownerElement.setAttribute(this.name, this._value);
  }
  get nodeValue() {
    return this._value;
  }
  get textContent() {
    return this._value;
  }
  get nodeType() {
    return 2;
  }
}

class NamedNodeMap {
  constructor(owner) {
    const flat = n.attrs(owner[kId]);
    this.length = flat.length / 2;
    for (let i = 0; i < flat.length; i += 2) this[i / 2] = new Attr(owner, flat[i], flat[i + 1]);
  }
  item(i) {
    return this[i] || null;
  }
  getNamedItem(name) {
    for (let i = 0; i < this.length; i++) if (this[i].name === name) return this[i];
    return null;
  }
  *[Symbol.iterator]() {
    for (let i = 0; i < this.length; i++) yield this[i];
  }
}

// The last one that was valid: a loop over elements gives the same to each.
let lastToken = null;
class DOMTokenList {
  constructor(owner, attr) {
    this._owner = owner;
    this._attr = attr;
    this._text = '';
    this._known = [];
  }
  // The tokens, for reading only: pages ask for them far more often than the
  // attribute changes.
  _read() {
    const v = n.attr(this._owner[kId], this._attr) || '';
    if (v !== this._text) {
      const out = [];
      for (const t of v.split(/[\t\n\f\r ]+/)) if (t !== '' && !out.includes(t)) out.push(t);
      this._text = v;
      this._known = out;
    }
    return this._known;
  }
  _tokens() {
    return this._read().slice();
  }
  _write(tokens) {
    this._owner.setAttribute(this._attr, tokens.join(' '));
  }
  _check(token, method) {
    if (token === '') throw domError('SyntaxError', `Failed to execute '${method}' on 'DOMTokenList': The token provided must not be empty.`);
    if (token === lastToken) return;
    if (/[\t\n\f\r ]/.test(token)) throw domError('InvalidCharacterError', `Failed to execute '${method}' on 'DOMTokenList': The token provided ('${token}') contains HTML space characters, which are not valid in tokens.`);
    lastToken = token;
  }
  get length() {
    return this._read().length;
  }
  get value() {
    return n.attr(this._owner[kId], this._attr) || '';
  }
  set value(v) {
    this._owner.setAttribute(this._attr, String(v));
  }
  item(i) {
    const t = this._read()[i];
    return t === undefined ? null : t;
  }
  contains(token) {
    return this._read().includes(String(token));
  }
  add(...tokens) {
    const list = this._tokens();
    for (let t of tokens) {
      t = String(t);
      this._check(t, 'add');
      if (!list.includes(t)) list.push(t);
    }
    this._write(list);
  }
  remove(...tokens) {
    let list = this._tokens();
    for (let t of tokens) {
      t = String(t);
      this._check(t, 'remove');
      list = list.filter((x) => x !== t);
    }
    if (n.attr(this._owner[kId], this._attr) !== undefined || list.length > 0) this._write(list);
  }
  toggle(token, force) {
    token = String(token);
    this._check(token, 'toggle');
    const list = this._read();
    const has = list.includes(token);
    if (has) {
      if (force === true) return true;
      this._write(list.filter((x) => x !== token));
      return false;
    }
    if (force === false) return false;
    this._write([...list, token]);
    return true;
  }
  replace(a, b) {
    a = String(a);
    b = String(b);
    this._check(a, 'replace');
    this._check(b, 'replace');
    const list = this._tokens();
    const i = list.indexOf(a);
    if (i < 0) return false;
    if (list.includes(b)) list.splice(i, 1);
    else list[i] = b;
    this._write(list);
    return true;
  }
  supports() {
    return true;
  }
  forEach(fn, thisArg) {
    this._tokens().forEach((t, i) => fn.call(thisArg, t, i, this));
  }
  keys() {
    return this._tokens().keys();
  }
  values() {
    return this._tokens().values();
  }
  entries() {
    return this._tokens().entries();
  }
  toString() {
    return this.value;
  }
  [Symbol.iterator]() {
    return this._tokens().values();
  }
}
const tokenListHandler = {
  get(target, p) {
    const i = indexProp(p);
    if (i >= 0) return target._read()[i];
    const v = Reflect.get(target, p, target);
    return typeof v === 'function' ? v.bind(target) : v;
  },
  set(target, p, v) {
    return Reflect.set(target, p, v, target);
  },
};

const camelToKebab = (s) => (s.startsWith('--') ? s : s.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`));

// The inline style of an element. The `style` attribute is the store: the
// engine parses a declaration into its block and serializes the block back,
// so the attribute reads the way a browser normalizes it.
// Splits a declaration block as the engine serializes it.
function declarations(text) {
  const out = [];
  let depth = 0;
  let quote = '';
  let start = 0;
  const push = (end) => {
    const d = text.slice(start, end);
    const i = d.indexOf(':');
    if (i > 0) {
      let value = d.slice(i + 1).trim();
      const important = /!\s*important$/i.test(value);
      if (important) value = value.replace(/\s*!\s*important$/i, '');
      out.push([d.slice(0, i).trim(), value, important]);
    }
  };
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quote !== '') {
      if (c === '\\') i++;
      else if (c === quote) quote = '';
    } else if (c === '"' || c === "'") quote = c;
    else if (c === '(') depth++;
    else if (c === ')') depth--;
    else if (c === ';' && depth === 0) {
      push(i);
      start = i + 1;
    }
  }
  push(text.length);
  return out;
}

// A number as Blink prints it: six significant digits of the value given.
const blinkNumber = (text) => String(Number(Number(text).toPrecision(6)));
const SVG_NUMBER_LENGTHS = new Set(['stroke-dasharray', 'stroke-dashoffset', 'stroke-width', 'cx', 'cy', 'r', 'rx', 'ry', 'x', 'y']);

class CSSStyleDeclaration {
  constructor(owner) {
    this._owner = owner;
  }
  _decls() {
    const text = n.attr(this._owner[kId], 'style');
    return text === undefined || text === '' ? [] : declarations(text);
  }
  // Rewrites the attribute where it has to read differently from the
  // engine's serialization: values given as numbers (see setProperty), and
  // the order of the declarations before an update.
  _exact(order) {
    const exact = stateOf(this._owner).exact;
    if ((exact === undefined || exact.size === 0) && !order) return;
    let changed = false;
    let decls = this._decls();
    if (order) {
      const at = (name) => {
        const i = order.indexOf(name);
        return i < 0 ? order.length : i;
      };
      const sorted = decls.map((d, i) => [d, i]).sort((a, b) => at(a[0][0]) - at(b[0][0]) || a[1] - b[1]);
      if (sorted.some((x, i) => x[1] !== i)) changed = true;
      decls = sorted.map((x) => x[0]);
    }
    const text = decls
      .map((d) => {
        const want = exact !== undefined ? exact.get(d[0]) : undefined;
        if (want !== undefined && want !== d[1]) changed = true;
        return `${d[0]}: ${want !== undefined ? want : d[1]}${d[2] ? ' !important' : ''};`;
      })
      .join(' ');
    if (changed) n.setAttr(this._owner[kId], 'style', text);
  }
  get cssText() {
    return n.attr(this._owner[kId], 'style') || '';
  }
  set cssText(v) {
    const text = String(v === null || v === undefined ? '' : v);
    stateOf(this._owner).exact = undefined;
    this._owner.setAttribute('style', text);
    // Read back in the engine's serialization.
    n.styleNormalize(this._owner[kId]);
  }
  get length() {
    return this._decls().length;
  }
  item(i) {
    const d = this._decls()[i];
    return d === undefined ? '' : d[0];
  }
  getPropertyValue(name) {
    name = String(name);
    if (!name.startsWith('--')) name = name.toLowerCase();
    const decls = this._decls();
    for (let i = decls.length - 1; i >= 0; i--) if (decls[i][0] === name) return decls[i][1];
    return '';
  }
  getPropertyPriority(name) {
    name = String(name);
    const d = this._decls().find((x) => x[0] === name);
    return d !== undefined && d[2] ? 'important' : '';
  }
  setProperty(name, value, priority) {
    name = String(name);
    if (!name.startsWith('--')) name = name.toLowerCase();
    if (value === null || value === undefined || value === '') {
      this.removeProperty(name);
      return;
    }
    const id = this._owner[kId];
    const old = moCount > 0 ? n.attr(id, 'style') : undefined;
    if (priority === 'important') {
      const rest = this._decls().filter((d) => d[0] !== name);
      const text = rest.map((d) => `${d[0]}: ${d[1]}${d[2] ? ' !important' : ''};`).join(' ');
      n.setAttr(id, 'style', `${text} ${name}: ${String(value)} !important;`);
      n.styleNormalize(id);
    } else {
      value = String(value);
      // A property that is set again keeps its place in the block; the
      // style engine moves it to the end.
      const text = n.attr(id, 'style');
      const order = text !== undefined && text.includes(name) ? this._decls().map((d) => d[0]) : null;
      n.styleSet(id, name, value);
      const state = stateOf(this._owner);
      let exact;
      if (SVG_NUMBER_LENGTHS.has(name) && /^[-+\d.eE,\s]+$/.test(value)) {
        // Blink keeps a unitless number of an SVG length as a number; the
        // style engine here writes it as pixels.
        exact = value.trim().split(/[\s,]+/).map(blinkNumber).join(', ');
      } else if (value.length > 7 && !name.startsWith('--')) {
        // A number with more digits than are printed: Blink rounds the
        // number that was given, the style engine its single precision
        // form, and the two differ in the last digit at a tie.
        const m = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)([a-zA-Z%]*)\s*$/.exec(value);
        if (m !== null) {
          const mine = this._decls().find((d) => d[0] === name);
          const unit = m[2].toLowerCase();
          if (mine !== undefined && mine[1].endsWith(unit) && /^[-+\d.eE]+$/.test(mine[1].slice(0, mine[1].length - unit.length))) exact = blinkNumber(m[1]) + unit;
        }
      }
      if (exact !== undefined) {
        if (state.exact === undefined) state.exact = new Map();
        state.exact.set(name, exact);
      } else if (state.exact !== undefined) state.exact.delete(name);
      this._exact(order !== null && order.includes(name) && order[order.length - 1] !== name ? order : null);
    }
    if (moCount > 0) moQueue(this._owner, moRecord('attributes', this._owner, { attributeName: 'style', oldValue: old === undefined ? null : old }));
  }
  removeProperty(name) {
    name = String(name);
    if (!name.startsWith('--')) name = name.toLowerCase();
    const id = this._owner[kId];
    const before = n.attr(id, 'style');
    if (before === undefined || before === '') return '';
    const v = this.getPropertyValue(name);
    n.styleDel(id, name);
    const exact = stateOf(this._owner).exact;
    if (exact !== undefined) exact.delete(name);
    this._exact();
    if (moCount > 0 && n.attr(id, 'style') !== before) moQueue(this._owner, moRecord('attributes', this._owner, { attributeName: 'style', oldValue: before }));
    return v;
  }
  [Symbol.iterator]() {
    return this._decls()
      .map((d) => d[0])
      .values();
  }
}
const styleHandler = {
  get(target, p) {
    if (typeof p !== 'string') return Reflect.get(target, p, target);
    if (p in target) {
      const v = Reflect.get(target, p, target);
      return typeof v === 'function' ? v.bind(target) : v;
    }
    const i = indexProp(p);
    if (i >= 0) return target.item(i);
    return target.getPropertyValue(p === 'cssFloat' ? 'float' : camelToKebab(p));
  },
  set(target, p, v) {
    if (typeof p !== 'string' || p === 'cssText' || p.startsWith('_')) return Reflect.set(target, p, v, target);
    target.setProperty(p === 'cssFloat' ? 'float' : camelToKebab(p), v === null ? '' : v);
    return true;
  },
  has(target, p) {
    return typeof p === 'string' ? p in target || n.cssSupports(camelToKebab(p)) === 1 : p in target;
  },
};

const kebabToCamel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
const datasetHandler = {
  get(el, p) {
    if (typeof p !== 'string') return undefined;
    return n.attr(el[kId], `data-${camelToKebab(p)}`);
  },
  set(el, p, v) {
    el.setAttribute(`data-${camelToKebab(p)}`, String(v));
    return true;
  },
  has(el, p) {
    return typeof p === 'string' && n.attr(el[kId], `data-${camelToKebab(p)}`) !== undefined;
  },
  deleteProperty(el, p) {
    el.removeAttribute(`data-${camelToKebab(p)}`);
    return true;
  },
  ownKeys(el) {
    const flat = n.attrs(el[kId]);
    const keys = [];
    for (let i = 0; i < flat.length; i += 2) if (flat[i].startsWith('data-')) keys.push(kebabToCamel(flat[i].slice(5)));
    return keys;
  },
  getOwnPropertyDescriptor(el, p) {
    const v = typeof p === 'string' ? n.attr(el[kId], `data-${camelToKebab(p)}`) : undefined;
    return v === undefined ? undefined : { value: v, writable: true, enumerable: true, configurable: true };
  },
};

class DOMRect {
  constructor(x = 0, y = 0, width = 0, height = 0) {
    this.x = x;
    this.y = y;
    this.width = width;
    this.height = height;
  }
  get left() {
    return Math.min(this.x, this.x + this.width);
  }
  get top() {
    return Math.min(this.y, this.y + this.height);
  }
  get right() {
    return Math.max(this.x, this.x + this.width);
  }
  get bottom() {
    return Math.max(this.y, this.y + this.height);
  }
  toJSON() {
    return { x: this.x, y: this.y, width: this.width, height: this.height, top: this.top, right: this.right, bottom: this.bottom, left: this.left };
  }
  static fromRect(r = {}) {
    return new DOMRect(r.x, r.y, r.width, r.height);
  }
}
const DOMRectReadOnly = DOMRect;

function stateOf(node) {
  let s = node[kState];
  if (s === undefined) s = node[kState] = {};
  return s;
}

class Element extends Node {
  get nodeType() {
    return 1;
  }
  get localName() {
    return this[kLocal];
  }
  get namespaceURI() {
    return NAMESPACES[this[kNs]];
  }
  get prefix() {
    return null;
  }
  get tagName() {
    return this[kNs] === 1 ? this[kLocal].toUpperCase() : this[kLocal];
  }
  get nodeName() {
    return this.tagName;
  }
  get id() {
    return n.attr(this[kId], 'id') || '';
  }
  set id(v) {
    this.setAttribute('id', v);
  }
  get className() {
    return n.attr(this[kId], 'class') || '';
  }
  set className(v) {
    this.setAttribute('class', v);
  }
  get classList() {
    const s = stateOf(this);
    if (s.classList === undefined) s.classList = new Proxy(new DOMTokenList(this, 'class'), tokenListHandler);
    return s.classList;
  }
  set classList(v) {
    this.setAttribute('class', v);
  }
  get slot() {
    return n.attr(this[kId], 'slot') || '';
  }
  set slot(v) {
    this.setAttribute('slot', v);
  }
  get attributes() {
    return new NamedNodeMap(this);
  }
  getAttributeNames() {
    const flat = n.attrs(this[kId]);
    const names = [];
    for (let i = 0; i < flat.length; i += 2) names.push(flat[i]);
    return names;
  }
  hasAttributes() {
    return n.attrs(this[kId]).length > 0;
  }
  getAttribute(name) {
    const v = n.attr(this[kId], this._attrName(name));
    return v === undefined ? null : v;
  }
  getAttributeNS(ns, name) {
    return this.getAttribute(name);
  }
  getAttributeNode(name) {
    const v = this.getAttribute(name);
    return v === null ? null : new Attr(this, String(name), v);
  }
  _attrName(name) {
    name = String(name);
    return this[kNs] === 1 ? name.toLowerCase() : name;
  }
  setAttribute(name, value) {
    name = this._attrName(name);
    if (name === '' || /[\s/>=\0]/.test(name)) throw domError('InvalidCharacterError', `Failed to execute 'setAttribute' on 'Element': '${name}' is not a valid attribute name.`);
    value = String(value);
    const id = this[kId];
    if (moCount > 0) {
      const old = n.attr(id, name);
      moQueue(this, moRecord('attributes', this, { attributeName: name, oldValue: old === undefined ? null : old }));
    }
    if (name.charCodeAt(0) === 111 && name.charCodeAt(1) === 110) inlineHandlers = true;
    this._setAttr(name, value);
  }
  _setAttr(name, value) {
    if (name === 'id' && typeof nameId === 'function') nameId(String(value));
    if (reactions === 0) return n.setAttr(this[kId], name, value);
    const old = customCount > 0 ? n.attr(this[kId], name) : undefined;
    n.setAttr(this[kId], name, value);
    if (customCount > 0) customAttribute(this, name, old === undefined ? null : old, String(value));
    if (name === 'slot' || name === 'name') slotsChanged();
  }
  setAttributeNS(ns, name, value) {
    name = String(name);
    value = String(value);
    if (moCount > 0) {
      const old = n.attr(this[kId], name);
      moQueue(this, moRecord('attributes', this, { attributeName: name, attributeNamespace: ns, oldValue: old === undefined ? null : old }));
    }
    n.setAttrNS(this[kId], ns === null || ns === undefined ? '' : String(ns), name, value);
  }
  setAttributeNode(attr) {
    const old = this.getAttributeNode(attr.name);
    this.setAttribute(attr.name, attr.value);
    attr.ownerElement = this;
    return old;
  }
  removeAttribute(name) {
    name = this._attrName(name);
    const id = this[kId];
    if (moCount > 0) {
      const old = n.attr(id, name);
      if (old !== undefined) moQueue(this, moRecord('attributes', this, { attributeName: name, oldValue: old }));
    }
    this._delAttr(name);
  }
  _delAttr(name) {
    if (reactions === 0) return n.delAttr(this[kId], name);
    const old = n.attr(this[kId], name);
    n.delAttr(this[kId], name);
    if (old !== undefined && customCount > 0) customAttribute(this, name, old, null);
    if (name === 'slot' || name === 'name') slotsChanged();
  }
  removeAttributeNS(ns, name) {
    this.removeAttribute(name);
  }
  hasAttribute(name) {
    return n.attr(this[kId], this._attrName(name)) !== undefined;
  }
  hasAttributeNS(ns, name) {
    return this.hasAttribute(name);
  }
  toggleAttribute(name, force) {
    name = this._attrName(name);
    const has = n.attr(this[kId], name) !== undefined;
    if (has) {
      if (force === true) return true;
      this.removeAttribute(name);
      return false;
    }
    if (force === false) return false;
    this.setAttribute(name, '');
    return true;
  }
  matches(sel) {
    const r = n.matches(this[kId], String(sel));
    if (r === -2) throw selectorError(sel, 'matches');
    return r === 1;
  }
  webkitMatchesSelector(sel) {
    return this.matches(sel);
  }
  closest(sel) {
    const id = n.closest(this[kId], String(sel));
    if (id === -2) throw selectorError(sel, 'closest');
    return wrap(id, this);
  }
  getElementsByTagName(name) {
    name = String(name);
    return liveList(HTMLCollection.prototype, () => wrapAll(n.qa(this[kId], name === '*' ? '*' : CSS.escape(name)) || [], this));
  }
  getElementsByClassName(names) {
    const sel = String(names)
      .split(/\s+/)
      .filter(Boolean)
      .map((c) => `.${CSS.escape(c)}`)
      .join('');
    return liveList(HTMLCollection.prototype, () => (sel === '' ? [] : wrapAll(n.qa(this[kId], sel) || [], this)));
  }
  get innerHTML() {
    return n.inner(this[kId]);
  }
  set innerHTML(html) {
    html = html === null ? '' : String(html);
    if (html.includes(' on')) inlineHandlers = true;
    const left = customCount > 0 ? customsLeaving(this).filter((el) => el !== this) : null;
    if (moCount > 0) {
      const removed = [...this.childNodes];
      regroupRemoved(n.setInner(this[kId], html));
      moQueue(this, moRecord('childList', this, { removedNodes: removed, addedNodes: [...this.childNodes] }));
    } else regroupRemoved(n.setInner(this[kId], html));
    if (reactions > 0) {
      if (left !== null) customsRemoved(left);
      if (customCount > 0 && this.isConnected) for (const c of this.children) customsInserted(c[kId]);
      if (shadowCount > 0) slotsChanged();
    }
  }
  get outerHTML() {
    return n.outer(this[kId]);
  }
  set outerHTML(html) {
    const parent = this.parentNode;
    if (parent === null) return;
    const frag = wrap(n.parse(parent.nodeType === 1 ? parent[kId] : -1, String(html)));
    this.replaceWith(frag);
  }
  insertAdjacentHTML(position, html) {
    const where = String(position).toLowerCase();
    const outside = where === 'beforebegin' || where === 'afterend';
    const context = outside ? this.parentNode : this;
    if (context === null) throw domError('NoModificationAllowedError', 'The element has no parent.');
    if (String(html).includes(' on')) inlineHandlers = true;
    const frag = wrap(n.parse(context.nodeType === 1 ? context[kId] : -1, String(html)));
    this._adjacent(where, frag);
  }
  insertAdjacentElement(position, element) {
    this._adjacent(String(position).toLowerCase(), checkNode(element, 'insertAdjacentElement'));
    return element;
  }
  insertAdjacentText(position, text) {
    this._adjacent(String(position).toLowerCase(), documentTarget.createTextNode(String(text)));
  }
  _adjacent(where, node) {
    switch (where) {
      case 'beforebegin':
        if (this.parentNode !== null) insertNode(this.parentNode, node, this);
        break;
      case 'afterbegin':
        insertNode(this, node, this.firstChild);
        break;
      case 'beforeend':
        insertNode(this, node, null);
        break;
      case 'afterend':
        if (this.parentNode !== null) insertNode(this.parentNode, node, this.nextSibling);
        break;
      default:
        throw domError('SyntaxError', `The value provided ('${where}') is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'.`);
    }
  }
  get nextElementSibling() {
    return wrap(n.nextEl(this[kId]), this);
  }
  get previousElementSibling() {
    return wrap(n.prevEl(this[kId]), this);
  }
  remove() {
    if (n.parent(this[kId]) >= 0) removeNode(this);
  }
  before(...nodes) {
    const p = this.parentNode;
    if (p !== null) insertNode(p, nodesOf(nodes), this);
  }
  after(...nodes) {
    const p = this.parentNode;
    if (p !== null) insertNode(p, nodesOf(nodes), this.nextSibling);
  }
  replaceWith(...nodes) {
    const p = this.parentNode;
    if (p === null) return;
    const next = this.nextSibling;
    const node = nodesOf(nodes);
    removeNode(this);
    insertNode(p, node, next !== null && next.parentNode === p ? next : null);
  }
  getBoundingClientRect() {
    const r = n.rect(this[kId]);
    return new DOMRect(r[0], r[1], r[2], r[3]);
  }
  getClientRects() {
    // One rectangle per element: the fragments of an inline box that
    // wraps are reported as their union.
    if (n.rendered(this[kId]) !== 1) return [];
    const r = n.rect(this[kId]);
    return [new DOMRect(r[0], r[1], r[2], r[3])];
  }
  get clientLeft() {
    return n.client(this[kId])[0];
  }
  get clientTop() {
    return n.client(this[kId])[1];
  }
  get clientWidth() {
    return n.client(this[kId])[2];
  }
  get clientHeight() {
    return n.client(this[kId])[3];
  }
  get scrollLeft() {
    return n.scroll(this[kId])[0];
  }
  set scrollLeft(v) {
    n.setScroll(this[kId], Number(v) || 0, n.scroll(this[kId])[1]);
  }
  get scrollTop() {
    return n.scroll(this[kId])[1];
  }
  set scrollTop(v) {
    n.setScroll(this[kId], n.scroll(this[kId])[0], Number(v) || 0);
  }
  get scrollWidth() {
    return n.scroll(this[kId])[2];
  }
  get scrollHeight() {
    return n.scroll(this[kId])[3];
  }
  scrollTo(x, y) {
    const cur = n.scroll(this[kId]);
    if (x !== null && typeof x === 'object') n.setScroll(this[kId], x.left === undefined ? cur[0] : Number(x.left), x.top === undefined ? cur[1] : Number(x.top));
    else n.setScroll(this[kId], Number(x) || 0, Number(y) || 0);
  }
  scroll(x, y) {
    this.scrollTo(x, y);
  }
  scrollBy(x, y) {
    const cur = n.scroll(this[kId]);
    if (x !== null && typeof x === 'object') n.setScroll(this[kId], cur[0] + (Number(x.left) || 0), cur[1] + (Number(x.top) || 0));
    else n.setScroll(this[kId], cur[0] + (Number(x) || 0), cur[1] + (Number(y) || 0));
  }
  scrollIntoView(arg) {
    let block = 'start';
    let inline = 'nearest';
    if (arg === false) block = 'end';
    else if (arg !== null && typeof arg === 'object') {
      if (arg.block !== undefined) block = String(arg.block);
      if (arg.inline !== undefined) inline = String(arg.inline);
    }
    n.intoView(this[kId], block, inline);
  }
  scrollIntoViewIfNeeded() {
    n.intoViewIfNeeded(this[kId]);
  }
  checkVisibility() {
    return n.rendered(this[kId]) !== 0;
  }
  setPointerCapture(pointerId) {
    n.capture(this[kId], +pointerId, 1);
  }
  releasePointerCapture(pointerId) {
    n.capture(this[kId], +pointerId, 0);
  }
  hasPointerCapture(pointerId) {
    return n.captured(this[kId], +pointerId) !== 0;
  }
  animate(keyframes, options) {
    const animation = new Animation(this, options);
    let found = animations.get(this);
    if (found === undefined) animations.set(this, (found = new Set()));
    found.add(animation);
    return animation;
  }
  getAnimations() {
    const found = animations.get(this);
    return found === undefined ? [] : [...found];
  }
  get shadowRoot() {
    return null;
  }
  get role() {
    return this.getAttribute('role');
  }
  set role(v) {
    this.setAttribute('role', v);
  }
}
mixin(Element.prototype, ParentNode);
for (const aria of ['Label', 'Hidden', 'Expanded', 'Selected', 'Checked', 'Disabled', 'Pressed', 'Current', 'Controls', 'Describedby', 'Labelledby', 'Live', 'Modal', 'Orientation', 'Valuenow', 'Valuemin', 'Valuemax', 'Haspopup', 'Busy', 'Invalid', 'Required', 'Readonly']) {
  const attr = `aria-${aria.toLowerCase()}`;
  const prop = `aria${aria === 'Describedby' ? 'DescribedBy' : aria === 'Labelledby' ? 'LabelledBy' : aria === 'Valuenow' ? 'ValueNow' : aria === 'Valuemin' ? 'ValueMin' : aria === 'Valuemax' ? 'ValueMax' : aria === 'Haspopup' ? 'HasPopup' : aria === 'Readonly' ? 'ReadOnly' : aria}`;
  Object.defineProperty(Element.prototype, prop, {
    get() {
      return this.getAttribute(attr);
    },
    set(v) {
      if (v === null || v === undefined) this.removeAttribute(attr);
      else this.setAttribute(attr, v);
    },
    enumerable: true,
    configurable: true,
  });
}

// Tree walking, for the hydration bootstrap's comment search.
const NodeFilter = {
  FILTER_ACCEPT: 1,
  FILTER_REJECT: 2,
  FILTER_SKIP: 3,
  SHOW_ALL: 0xffffffff,
  SHOW_ELEMENT: 1,
  SHOW_ATTRIBUTE: 2,
  SHOW_TEXT: 4,
  SHOW_CDATA_SECTION: 8,
  SHOW_PROCESSING_INSTRUCTION: 0x40,
  SHOW_COMMENT: 0x80,
  SHOW_DOCUMENT: 0x100,
  SHOW_DOCUMENT_TYPE: 0x200,
  SHOW_DOCUMENT_FRAGMENT: 0x400,
};

class TreeWalker {
  constructor(root, whatToShow, filter) {
    this.root = root;
    this.whatToShow = whatToShow === undefined ? 0xffffffff : whatToShow >>> 0;
    this.filter = filter === undefined ? null : filter;
    this.currentNode = root;
  }
  _accept(node) {
    if (!((1 << (node.nodeType - 1)) & this.whatToShow)) return 3;
    const f = this.filter;
    if (f === null) return 1;
    return typeof f === 'function' ? f(node) : f.acceptNode(node);
  }
  nextNode() {
    let node = this.currentNode;
    let result = 1;
    for (;;) {
      let child = result === 2 ? null : node.firstChild;
      while (child !== null) {
        node = child;
        result = this._accept(node);
        if (result === 1) {
          this.currentNode = node;
          return node;
        }
        child = result === 2 ? null : node.firstChild;
      }
      let sibling = null;
      let temp = node;
      while (temp !== null) {
        if (temp === this.root) return null;
        sibling = temp.nextSibling;
        if (sibling !== null) {
          node = sibling;
          break;
        }
        temp = temp.parentNode;
      }
      if (temp === null) return null;
      result = this._accept(node);
      if (result === 1) {
        this.currentNode = node;
        return node;
      }
    }
  }
  previousNode() {
    let node = this.currentNode;
    while (node !== this.root) {
      let sibling = node.previousSibling;
      while (sibling !== null) {
        node = sibling;
        let result = this._accept(node);
        while (result !== 2 && node.lastChild !== null) {
          node = node.lastChild;
          result = this._accept(node);
        }
        if (result === 1) {
          this.currentNode = node;
          return node;
        }
        sibling = node.previousSibling;
      }
      if (node === this.root || node.parentNode === null) return null;
      node = node.parentNode;
      if (this._accept(node) === 1) {
        this.currentNode = node;
        return node;
      }
    }
    return null;
  }
  parentNode() {
    let node = this.currentNode;
    while (node !== null && node !== this.root) {
      node = node.parentNode;
      if (node !== null && this._accept(node) === 1) {
        this.currentNode = node;
        return node;
      }
    }
    return null;
  }
  firstChild() {
    for (let c = this.currentNode.firstChild; c !== null; c = c.nextSibling) {
      if (this._accept(c) === 1) {
        this.currentNode = c;
        return c;
      }
    }
    return null;
  }
  lastChild() {
    for (let c = this.currentNode.lastChild; c !== null; c = c.previousSibling) {
      if (this._accept(c) === 1) {
        this.currentNode = c;
        return c;
      }
    }
    return null;
  }
  nextSibling() {
    for (let c = this.currentNode.nextSibling; c !== null; c = c.nextSibling) {
      if (this._accept(c) === 1) {
        this.currentNode = c;
        return c;
      }
    }
    return null;
  }
  previousSibling() {
    for (let c = this.currentNode.previousSibling; c !== null; c = c.previousSibling) {
      if (this._accept(c) === 1) {
        this.currentNode = c;
        return c;
      }
    }
    return null;
  }
}

class NodeIterator {
  constructor(root, whatToShow, filter) {
    this._w = new TreeWalker(root, whatToShow, filter);
    this.root = root;
    this._first = true;
  }
  nextNode() {
    if (this._first) {
      this._first = false;
      if (this._w._accept(this.root) === 1) return this.root;
    }
    return this._w.nextNode();
  }
  detach() {}
}

// Ranges and the selection. The places are kept by the document, which moves them when
// it changes (`krate_doc::editing`, `blitz_dom::live`).

const placeRegistry = new FinalizationRegistry((at) => {
  if (n.placeFree(at) === 0) deadPlaces.push(at);
});
// Those whose range was collected while the document was not at hand.
const deadPlaces = [];

function nodeOf(id) {
  return id === mainDocId ? documentTarget : wrap(id);
}

function checkPlace(node, offset, what) {
  checkNode(node, what);
  offset = Number(offset) >>> 0;
  const length = n.length(node[kId]);
  if (offset > length) throw domError('IndexSizeError', `Failed to execute '${what}': The offset ${offset} is larger than the node's length (${length}).`);
  return offset;
}

class StaticRange {
  constructor(init) {
    for (const k of ['startContainer', 'startOffset', 'endContainer', 'endOffset']) this[k] = init[k];
  }
  get collapsed() {
    return this.startContainer === this.endContainer && this.startOffset === this.endOffset;
  }
}

const kStart = Symbol('start');
const kEnd = Symbol('end');
// The nodes a range is in stay as long as it does.
const kHeld = Symbol('held');

class Range {
  constructor() {
    this[kStart] = n.place(mainDocId, 0);
    this[kEnd] = n.place(mainDocId, 0);
    this[kHeld] = [documentTarget, documentTarget];
    placeRegistry.register(this, this[kStart]);
    placeRegistry.register(this, this[kEnd]);
    while (deadPlaces.length > 0) n.placeFree(deadPlaces.pop());
  }
  get startContainer() {
    return nodeOf(n.placeGet(this[kStart])[0]);
  }
  get startOffset() {
    return n.placeGet(this[kStart])[1];
  }
  get endContainer() {
    return nodeOf(n.placeGet(this[kEnd])[0]);
  }
  get endOffset() {
    return n.placeGet(this[kEnd])[1];
  }
  get collapsed() {
    const [a, b] = this._ends();
    return a[0] === b[0] && a[1] === b[1];
  }
  get commonAncestorContainer() {
    let a = this.startContainer;
    const end = this.endContainer;
    while (a !== null && !a.contains(end)) a = a.parentNode;
    return a;
  }
  _ends() {
    return [n.placeGet(this[kStart]), n.placeGet(this[kEnd])];
  }
  _flat() {
    const [a, b] = this._ends();
    return [a[0], a[1], b[0], b[1]];
  }
  _put(which, node, offset) {
    n.placeSet(which === 0 ? this[kStart] : this[kEnd], node[kId], offset);
    this[kHeld][which] = node;
  }
  // The selection follows the range it was given.
  _moved() {
    if (selection._range === this) selection._follow();
  }
  setStart(node, offset) {
    offset = checkPlace(node, offset, 'setStart');
    this._put(0, node, offset);
    const order = n.placeCompare(...this._flat());
    if (order > 0 || order === -2) this._put(1, node, offset);
    this._moved();
  }
  setEnd(node, offset) {
    offset = checkPlace(node, offset, 'setEnd');
    this._put(1, node, offset);
    const order = n.placeCompare(...this._flat());
    if (order > 0 || order === -2) this._put(0, node, offset);
    this._moved();
  }
  static _parent(node, what) {
    const parent = checkNode(node, what).parentNode;
    if (parent === null) throw domError('InvalidNodeTypeError', `Failed to execute '${what}' on 'Range': the given Node has no parent.`);
    return parent;
  }
  static _index(node) {
    let i = 0;
    for (let p = node.previousSibling; p !== null; p = p.previousSibling) i++;
    return i;
  }
  setStartBefore(node) {
    this.setStart(Range._parent(node, 'setStartBefore'), Range._index(node));
  }
  setStartAfter(node) {
    this.setStart(Range._parent(node, 'setStartAfter'), Range._index(node) + 1);
  }
  setEndBefore(node) {
    this.setEnd(Range._parent(node, 'setEndBefore'), Range._index(node));
  }
  setEndAfter(node) {
    this.setEnd(Range._parent(node, 'setEndAfter'), Range._index(node) + 1);
  }
  selectNode(node) {
    const parent = Range._parent(node, 'selectNode');
    const at = Range._index(node);
    this._put(0, parent, at);
    this._put(1, parent, at + 1);
    this._moved();
  }
  selectNodeContents(node) {
    checkNode(node, 'selectNodeContents');
    this._put(0, node, 0);
    this._put(1, node, n.length(node[kId]));
    this._moved();
  }
  collapse(toStart = false) {
    if (toStart) this._put(1, this.startContainer, this.startOffset);
    else this._put(0, this.endContainer, this.endOffset);
    this._moved();
  }
  _set(place) {
    const node = nodeOf(place[0]);
    this._put(0, node, place[1]);
    this._put(1, node, place[1]);
    this._moved();
  }
  deleteContents() {
    this._set(n.rangeDelete(...this._flat()));
  }
  extractContents() {
    const frag = documentTarget.createDocumentFragment();
    this._set(n.rangeExtract(...this._flat(), frag[kId]));
    return frag;
  }
  cloneContents() {
    const frag = documentTarget.createDocumentFragment();
    n.rangeClone(...this._flat(), frag[kId]);
    return frag;
  }
  insertNode(node) {
    checkNode(node, 'insertNode');
    const at = this.startContainer;
    if (at === node || at.nodeType === 8 || (at.nodeType === 3 && at.parentNode === null)) throw domError('HierarchyRequestError', "Failed to execute 'insertNode' on 'Range': This node type does not support this method.");
    const was = this.collapsed;
    let parent = at;
    let next;
    if (at.nodeType === 3) {
      parent = at.parentNode;
      next = at.splitText(this.startOffset);
    } else next = at.childNodes[this.startOffset] || null;
    if (next === node) next = node.nextSibling;
    if (node.parentNode !== null) node.remove();
    let end = next === null ? n.length(parent[kId]) : Range._index(next);
    end += node.nodeType === 11 ? node.childNodes.length : 1;
    insertNode(parent, node, next);
    if (was) {
      this._put(1, parent, end);
      this._moved();
    }
  }
  surroundContents(parent) {
    checkNode(parent, 'surroundContents');
    for (const [a, b] of [
      [this.startContainer, this.endContainer],
      [this.endContainer, this.startContainer],
    ]) {
      const el = a.nodeType === 3 ? a.parentNode : a;
      if (!el.contains(b)) throw domError('InvalidStateError', "Failed to execute 'surroundContents' on 'Range': The Range has partially selected a non-Text node.");
    }
    const frag = this.extractContents();
    if (parent.firstChild !== null) replaceAll(parent, null);
    this.insertNode(parent);
    parent.appendChild(frag);
    this.selectNode(parent);
  }
  createContextualFragment(html) {
    const c = this.startContainer;
    const el = c.nodeType === 1 ? c : c.parentElement;
    return wrap(n.parse(el !== null ? el[kId] : -1, String(html)));
  }
  compareBoundaryPoints(how, other) {
    const [a, b] = this._ends();
    const [c, d] = other._ends();
    const pairs = [
      [a, c],
      [b, c],
      [b, d],
      [a, d],
    ][how];
    if (pairs === undefined) throw domError('NotSupportedError', `The comparison method provided must be one of 'START_TO_START', 'START_TO_END', 'END_TO_END', or 'END_TO_START'.`);
    const order = n.placeCompare(pairs[0][0], pairs[0][1], pairs[1][0], pairs[1][1]);
    if (order === -2) throw domError('WrongDocumentError', 'The two Ranges are not in the same tree.');
    return order;
  }
  comparePoint(node, offset) {
    offset = checkPlace(node, offset, 'comparePoint');
    const [a, b] = this._ends();
    const order = n.placeCompare(node[kId], offset, a[0], a[1]);
    if (order === -2) throw domError('WrongDocumentError', 'The node provided and the Range are not in the same tree.');
    if (order < 0) return -1;
    return n.placeCompare(node[kId], offset, b[0], b[1]) > 0 ? 1 : 0;
  }
  isPointInRange(node, offset) {
    try {
      return this.comparePoint(node, offset) === 0;
    } catch (e) {
      if (e.name === 'WrongDocumentError') return false;
      throw e;
    }
  }
  intersectsNode(node) {
    const parent = checkNode(node, 'intersectsNode').parentNode;
    const [a, b] = this._ends();
    if (parent === null) return n.placeCompare(node[kId], 0, a[0], a[1]) !== -2;
    const at = Range._index(node);
    return n.placeCompare(parent[kId], at, b[0], b[1]) === -1 && n.placeCompare(parent[kId], at + 1, a[0], a[1]) === 1;
  }
  getClientRects() {
    const flat = n.rangeRects(...this._flat());
    const out = [];
    for (let i = 0; i < flat.length; i += 4) out.push(new DOMRect(flat[i], flat[i + 1], flat[i + 2], flat[i + 3]));
    out.item = (i) => out[i] || null;
    return out;
  }
  getBoundingClientRect() {
    const all = this.getClientRects();
    const rects = all.filter((r) => r.width > 0 && r.height > 0);
    if (rects.length === 0) return all.length > 0 ? all[0] : new DOMRect();
    const x = Math.min(...rects.map((r) => r.left));
    const y = Math.min(...rects.map((r) => r.top));
    return new DOMRect(x, y, Math.max(...rects.map((r) => r.right)) - x, Math.max(...rects.map((r) => r.bottom)) - y);
  }
  cloneRange() {
    const r = new Range();
    r._put(0, this.startContainer, this.startOffset);
    r._put(1, this.endContainer, this.endOffset);
    return r;
  }
  detach() {}
  toString() {
    return n.rangeText(...this._flat());
  }
}
for (const [k, v] of Object.entries({ START_TO_START: 0, START_TO_END: 1, END_TO_END: 2, END_TO_START: 3 })) {
  Object.defineProperty(Range, k, { value: v, enumerable: true });
  Object.defineProperty(Range.prototype, k, { value: v, enumerable: true });
}

class DOMImplementation {
  createHTMLDocument(title) {
    const doc = wrap(n.parseDoc(`<!doctype html><html><head>${title === undefined ? '' : `<title>${String(title).replace(/&/g, '&amp;').replace(/</g, '&lt;')}</title>`}</head><body></body></html>`));
    return doc;
  }
  hasFeature() {
    return true;
  }
}

class Document extends Node {
  get nodeType() {
    return 9;
  }
  get nodeName() {
    return '#document';
  }
  get ownerDocument() {
    return null;
  }
  get textContent() {
    return null;
  }
  set textContent(v) {}
  get documentElement() {
    return wrap(n.firstEl(this[kId]), this);
  }
  get head() {
    const root = this.documentElement;
    if (root === null) return null;
    for (let c = root.firstElementChild; c !== null; c = c.nextElementSibling) if (c.localName === 'head') return c;
    return null;
  }
  get body() {
    const root = this.documentElement;
    if (root === null) return null;
    for (let c = root.firstElementChild; c !== null; c = c.nextElementSibling) if (c.localName === 'body' || c.localName === 'frameset') return c;
    return null;
  }
  get title() {
    const t = this.querySelector('title');
    return t === null ? '' : t.textContent.replace(/[\t\n\f\r ]+/g, ' ').trim();
  }
  set title(v) {
    let t = this.querySelector('title');
    if (t === null) {
      const head = this.head;
      if (head === null) return;
      t = this.createElement('title');
      head.appendChild(t);
    }
    t.textContent = String(v);
  }
  get doctype() {
    return null;
  }
  get compatMode() {
    return 'CSS1Compat';
  }
  get characterSet() {
    return 'UTF-8';
  }
  get charset() {
    return 'UTF-8';
  }
  get contentType() {
    return 'text/html';
  }
  get implementation() {
    return new DOMImplementation();
  }
  get defaultView() {
    return this === documentTarget ? windowTarget : null;
  }
  get URL() {
    return this === documentTarget ? locationHref() : 'about:blank';
  }
  get documentURI() {
    return this.URL;
  }
  get baseURI() {
    if (this !== documentTarget) return 'about:blank';
    const href = n.baseHref();
    return href === undefined ? locationHref() : new URL(href, locationHref()).href;
  }
  get readyState() {
    return this === documentTarget ? readyState : 'complete';
  }
  get visibilityState() {
    return 'visible';
  }
  get hidden() {
    return false;
  }
  hasFocus() {
    return true;
  }
  get activeElement() {
    if (this !== documentTarget) return null;
    const id = n.active();
    if (id < 0) return this.body;
    return shadowCount > 0 ? retarget(wrap(id, this), this) : wrap(id, this);
  }
  get currentScript() {
    return this === documentTarget ? currentScript : null;
  }
  get scrollingElement() {
    return this.documentElement;
  }
  get referrer() {
    return '';
  }
  get cookie() {
    return n.cookieGet();
  }
  set cookie(v) {
    n.cookieSet(String(v));
  }
  get dir() {
    const root = this.documentElement;
    return root ? root.getAttribute('dir') || '' : '';
  }
  get forms() {
    return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('form')]);
  }
  get images() {
    return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('img')]);
  }
  get links() {
    return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('a[href],area[href]')]);
  }
  get scripts() {
    return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('script')]);
  }
  get styleSheets() {
    return [];
  }
  get fonts() {
    return fontFaceSet;
  }
  get designMode() {
    return 'off';
  }
  createElement(name) {
    name = String(name);
    if (!/^[A-Za-z_:][^\s/>\0]*$/.test(name)) throw domError('InvalidCharacterError', `Failed to execute 'createElement' on 'Document': The tag name provided ('${name}') is not a valid name.`);
    const local = name.toLowerCase();
    const el = wrap(n.createElement(1, local));
    if (customCount > 0 && local.includes('-')) upgrade(el);
    if (local === 'script') {
      stateOf(el).fresh = true;
      stateOf(el).forceAsync = true;
      pendingScripts++;
    }
    return el;
  }
  createElementNS(ns, name) {
    name = String(name);
    const local = name.includes(':') ? name.slice(name.indexOf(':') + 1) : name;
    let index = NAMESPACES.indexOf(ns === undefined ? null : ns);
    if (index < 0) index = 0;
    const el = wrap(n.createElement(index, local));
    if (index === 1 && local === 'script') {
      stateOf(el).fresh = true;
      stateOf(el).forceAsync = true;
      pendingScripts++;
    }
    return el;
  }
  createTextNode(data) {
    return wrap(n.createText(String(data)));
  }
  createComment(data) {
    return wrap(n.createComment(String(data)));
  }
  createDocumentFragment() {
    return wrap(n.createFragment());
  }
  createAttribute(name) {
    return new Attr(null, String(name).toLowerCase(), '');
  }
  createEvent(kind) {
    const map = {
      event: Event,
      events: Event,
      htmlevents: Event,
      customevent: CustomEvent,
      uievent: UIEvent,
      uievents: UIEvent,
      mouseevent: MouseEvent,
      mouseevents: MouseEvent,
      keyboardevent: KeyboardEvent,
      focusevent: FocusEvent,
    };
    const C = map[String(kind).toLowerCase()];
    if (!C) throw domError('NotSupportedError', `The provided event type ('${kind}') is invalid.`);
    return new C('');
  }
  createRange() {
    return new Range();
  }
  createTreeWalker(root, whatToShow, filter) {
    return new TreeWalker(checkNode(root, 'createTreeWalker'), whatToShow, filter);
  }
  createNodeIterator(root, whatToShow, filter) {
    return new NodeIterator(checkNode(root, 'createNodeIterator'), whatToShow, filter);
  }
  importNode(node, deep) {
    checkNode(node, 'importNode');
    if (node.nodeType === 9) throw domError('NotSupportedError', 'The node provided is a document, which may not be imported.');
    return node.cloneNode(deep);
  }
  adoptNode(node) {
    checkNode(node, 'adoptNode');
    if (n.parent(node[kId]) >= 0) removeNode(node);
    return node;
  }
  getElementById(id) {
    if (this === documentTarget) return wrap(n.byId(String(id)), this);
    return this.querySelector(`#${CSS.escape(String(id))}`);
  }
  getElementsByTagName(name) {
    return Element.prototype.getElementsByTagName.call(this, name);
  }
  getElementsByClassName(names) {
    return Element.prototype.getElementsByClassName.call(this, names);
  }
  getElementsByName(name) {
    return this.querySelectorAll(`[name="${CSS.escape(String(name))}"]`);
  }
  elementFromPoint(x, y) {
    const found = wrap(n.fromPoint(Number(x), Number(y)), this);
    return found !== null && shadowCount > 0 ? retarget(found, this) : found;
  }
  elementsFromPoint(x, y) {
    const out = [];
    for (let el = this.elementFromPoint(x, y); el !== null; el = el.parentElement) out.push(el);
    return out;
  }
  getSelection() {
    return selection;
  }
  getAnimations() {
    return [];
  }
  execCommand(command, ui, value) {
    return n.exec(String(command), value === undefined || value === null ? '' : String(value));
  }
  queryCommandSupported(command) {
    return n.execSupported(String(command));
  }
  queryCommandEnabled(command) {
    return n.execEnabled(String(command));
  }
  queryCommandState(command) {
    return n.execOn(String(command));
  }
  queryCommandValue(command) {
    return n.execValue(String(command));
  }
  queryCommandIndeterm() {
    return false;
  }
  caretRangeFromPoint(x, y) {
    const at = n.caretAt(Number(x), Number(y));
    if (at.length === 0) return null;
    const r = new Range();
    r.setStart(nodeOf(at[0]), at[1]);
    return r;
  }
  caretPositionFromPoint(x, y) {
    const r = this.caretRangeFromPoint(x, y);
    if (r === null) return null;
    return { offsetNode: r.startContainer, offset: r.startOffset, getClientRect: () => r.getBoundingClientRect() };
  }
  open() {
    return this;
  }
  close() {}
  write() {
    n.log(2, 'document.write() is not supported by the native renderer', '');
  }
  writeln() {
    this.write();
  }
}
mixin(Document.prototype, ParentNode);

class Selection {
  constructor() {
    this._range = null;
  }
  _now() {
    return n.selGet();
  }
  get anchorNode() {
    const s = n.selGet();
    return s.length === 0 ? null : nodeOf(s[0]);
  }
  get anchorOffset() {
    const s = n.selGet();
    return s.length === 0 ? 0 : s[1];
  }
  get focusNode() {
    const s = n.selGet();
    return s.length === 0 ? null : nodeOf(s[2]);
  }
  get focusOffset() {
    const s = n.selGet();
    return s.length === 0 ? 0 : s[3];
  }
  get baseNode() {
    return this.anchorNode;
  }
  get baseOffset() {
    return this.anchorOffset;
  }
  get extentNode() {
    return this.focusNode;
  }
  get extentOffset() {
    return this.focusOffset;
  }
  get isCollapsed() {
    const s = n.selGet();
    return s.length === 0 || (s[0] === s[2] && s[1] === s[3]);
  }
  get rangeCount() {
    return n.selGet().length === 0 ? 0 : 1;
  }
  get type() {
    if (this.rangeCount === 0) return 'None';
    // A field has a selection of its own, which this stands for.
    return this.isCollapsed && n.selText() === '' ? 'Caret' : 'Range';
  }
  get direction() {
    const s = n.selGet();
    return s.length === 0 ? 'none' : s[4] === 1 ? 'backward' : 'forward';
  }
  getRangeAt(i) {
    const s = n.selGet();
    if (i !== 0 || s.length === 0) throw domError('IndexSizeError', `Failed to execute 'getRangeAt' on 'Selection': ${i} is not a valid index.`);
    const flat = s[4] === 1 ? [s[2], s[3], s[0], s[1]] : s.slice(0, 4);
    if (this._range !== null) {
      const now = this._range._flat();
      if (now.every((v, k) => v === flat[k])) return this._range;
    }
    const r = new Range();
    r._put(0, nodeOf(flat[0]), flat[1]);
    r._put(1, nodeOf(flat[2]), flat[3]);
    this._range = r;
    return r;
  }
  // The range the selection was made from has moved.
  _follow() {
    const r = this._range;
    if (!r.startContainer.isConnected && r.startContainer !== documentTarget) return;
    n.selSet(...r._flat());
  }
  addRange(range) {
    if (!(range instanceof Range)) throw new TypeError("Failed to execute 'addRange' on 'Selection': parameter 1 is not of type 'Range'.");
    if (this.rangeCount > 0 || !range.startContainer.getRootNode || range.startContainer.getRootNode() !== documentTarget) return;
    this._range = range;
    n.selSet(...range._flat());
  }
  removeRange(range) {
    if (!(range instanceof Range)) throw new TypeError("Failed to execute 'removeRange' on 'Selection': parameter 1 is not of type 'Range'.");
    if (range !== this._range) throw domError('NotFoundError', "Failed to execute 'removeRange' on 'Selection': The given Range isn't in this Selection.");
    this.removeAllRanges();
  }
  removeAllRanges() {
    this._range = null;
    n.selClear();
  }
  empty() {
    this.removeAllRanges();
  }
  _select(a, ao, f, fo) {
    this._range = null;
    if (!n.connected(a[kId]) && a !== documentTarget) return;
    if (!n.connected(f[kId]) && f !== documentTarget) return;
    n.selSet(a[kId], ao, f[kId], fo);
  }
  collapse(node, offset = 0) {
    if (node === null || node === undefined) return this.removeAllRanges();
    offset = checkPlace(node, offset, 'collapse');
    this._select(node, offset, node, offset);
  }
  setPosition(node, offset) {
    this.collapse(node, offset);
  }
  collapseToStart() {
    this._edge(0, 'collapseToStart');
  }
  collapseToEnd() {
    this._edge(1, 'collapseToEnd');
  }
  _edge(end, what) {
    const s = n.selGet();
    if (s.length === 0) throw domError('InvalidStateError', `Failed to execute '${what}' on 'Selection': there is no selection.`);
    const at = (s[4] === 1) === (end === 1) ? 0 : 2;
    this._range = null;
    n.selSet(s[at], s[at + 1], s[at], s[at + 1]);
  }
  extend(node, offset = 0) {
    const s = n.selGet();
    if (s.length === 0) throw domError('InvalidStateError', "Failed to execute 'extend' on 'Selection': This Selection object doesn't have any Ranges.");
    offset = checkPlace(node, offset, 'extend');
    this._select(nodeOf(s[0]), s[1], node, offset);
  }
  setBaseAndExtent(a, ao, f, fo) {
    if (a === null || f === null) return this.removeAllRanges();
    ao = checkPlace(a, ao, 'setBaseAndExtent');
    fo = checkPlace(f, fo, 'setBaseAndExtent');
    this._select(a, ao, f, fo);
  }
  selectAllChildren(node) {
    checkNode(node, 'selectAllChildren');
    this._select(node, 0, node, node.childNodes.length);
  }
  containsNode(node, partly = false) {
    const s = n.selGet();
    const parent = checkNode(node, 'containsNode').parentNode;
    if (s.length === 0 || parent === null) return false;
    const [a, ao, b, bo] = s[4] === 1 ? [s[2], s[3], s[0], s[1]] : s;
    const at = Range._index(node);
    const front = n.placeCompare(parent[kId], at, a, ao);
    const back = n.placeCompare(parent[kId], at + 1, b, bo);
    if (front !== -1 && back !== 1) return true;
    return partly && n.placeCompare(parent[kId], at, b, bo) === -1 && n.placeCompare(parent[kId], at + 1, a, ao) === 1;
  }
  deleteFromDocument() {
    n.selDelete();
  }
  modify(alter, direction, granularity) {
    const toward = ['forward', 'backward', 'left', 'right'].indexOf(String(direction).toLowerCase());
    if (toward >= 0) n.selModify(String(alter).toLowerCase() === 'extend' ? 1 : 0, toward, String(granularity));
  }
  getComposedRanges() {
    return this.rangeCount === 0 ? [] : [new StaticRange(this.getRangeAt(0))];
  }
  toString() {
    return n.selText();
  }
}
const selection = new Selection();

class DOMParser {
  parseFromString(text, type) {
    if (type !== 'text/html') {
      // XML kinds are parsed as HTML: enough for SVG snippets.
      n.log(2, `DOMParser: '${type}' is parsed as text/html`, '');
    }
    return wrap(n.parseDoc(String(text)));
  }
}

class XMLSerializer {
  serializeToString(node) {
    if (node.nodeType === 1) return node.outerHTML;
    if (node.nodeType === 9) return node.documentElement ? node.documentElement.outerHTML : '';
    if (node.nodeType === 11) return [...node.childNodes].map((c) => this.serializeToString(c)).join('');
    if (node.nodeType === 8) return `<!--${node.data}-->`;
    return node.textContent;
  }
}
