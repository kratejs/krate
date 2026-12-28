// Mounting Preact islands ("krate:island-preact"), shared by the Preact
// island entries of every page.

import { Component, Fragment, h, hydrate, options, render } from 'preact';
import { Suspense } from 'preact/compat';
import { useContext } from 'preact/hooks';
import 'krate:preact-action-forms';
import { forwarded, scopeOf, scopePut, scopeSet } from 'krate:context-keys';

// Effect order (Go's preactEffectOrderJS). Preact runs effects after the next
// frame, React before the next render: a Radix Tooltip opened by a hover
// received the "tooltip.open" its own effect sent on the previous commit
// only after it had opened, and closed at once. After a commit that ends a
// render, the next render first flushes the queue (Preact hands it to
// options.requestAnimationFrame). __c and __r are Preact's commit and render
// hooks. A portal commits in the middle of its parent's render: the
// vnodes being diffed (options.__krateOpen, as installDiscreteEffects in
// @krate/runtime/react-compat keeps them) tell a commit that ends one.
if (!options.__krateOpen) {
  const open = (options.__krateOpen = new Set());
  const { __b: diff, diffed, __e: error } = options;
  options.__b = (v) => {
    open.add(v);
    if (diff) diff(v);
  };
  options.diffed = (v) => {
    open.delete(v);
    if (diffed) diffed(v);
  };
  options.__e = function (e, v) {
    open.delete(v);
    return error.apply(this, arguments);
  };
}
if (!options.__krateEffectOrder) {
  options.__krateEffectOrder = true;
  let pending = null;
  let committed = false;
  const { requestAnimationFrame: raf, __c: commit, __r: rendered } = options;
  const afterFrame = (cb) => {
    if (raf) return raf(cb);
    let r = 0;
    const done = () => {
      clearTimeout(t);
      if (r) cancelAnimationFrame(r);
      setTimeout(cb);
    };
    const t = setTimeout(done, 35);
    if (typeof requestAnimationFrame == 'function') r = requestAnimationFrame(done);
  };
  options.requestAnimationFrame = (flush) => {
    pending = flush;
    afterFrame(() => {
      if (pending === flush) pending = null;
      flush();
    });
  };
  options.__c = (v, queue) => {
    if (commit) commit(v, queue);
    if (!options.__krateOpen.size) committed = true;
  };
  options.__r = (v) => {
    if (committed) {
      committed = false;
      const flush = pending;
      pending = null;
      if (flush) flush();
    }
    if (rendered) rendered(v);
  };
}

class Boundary extends Component {
  constructor(props) {
    super(props);
    this.state = { failed: false };
  }
  static getDerivedStateFromError() {
    return { failed: true };
  }
  componentDidCatch(error) {
    this.props.host.setAttribute('data-krate-island-error', '');
    console.error(error);
  }
  render() {
    if (!this.state.failed) return this.props.children;
    return h('span', { 'data-krate-island-error': '', role: 'alert' }, 'This component could not load.');
  }
}

// Slots: the server parts of an island of a server component, as Go's
// preactSlotJS, and the Krate elements among the props of an island in a
// static page (the page itself, for a provider in a layout). The server rendered a slot's nodes between
// <!--krate-slot:ID--> and <!--/krate-slot:ID--> where the island renders
// it, with no element around them, so child combinators (:has(> svg),
// space-y-*) match as in React. Preact cannot render foreign nodes: a slot
// renders an empty text vnode per node and, once diffed (before paint),
// puts each node in place of its text node and points the vnode at it
// (Preact's mangled _dom, __e, and the ancestors' first-node pointers), so
// Preact moves and removes them as its own and never diffs inside them.
//
// An empty text node of the slot's own stays before them. Looking for the
// place of a new node, Preact 10.24 steps over comments: with a comment first
// in the slot (an error boundary's marker) it took the node after it, which
// the update had just removed, and the island failed with the page in it.
//
// The nodes stay in the document while the island hydrates: a node that
// leaves and comes back is painted again, and text that changed size in
// between (a web font arrived) is reported as a new largest contentful
// paint. Before hydrating, mount holds the nodes of each server slot
// (hold): an empty text node before each stands in for it, which the slot's
// text vnode hydrates, and the node itself is hidden from Preact (from the
// parent's childNodes and its text node's nextSibling). A held node the
// first render did not ask for leaves the document once hydration is over
// (settle). A slot rendered again after a hide takes the same nodes back, so
// nested islands keep their state; a slot of a template (one the server did
// not render) parses its markup.

let pool = null;
const getters = {};
function domGet(k) {
  return getters[k] || (getters[k] = Object.getOwnPropertyDescriptor(Node.prototype, k).get);
}

function hold(n) {
  const host = n.parentNode;
  const next = domGet('nextSibling');
  const t = document.createTextNode('');
  host.insertBefore(t, n);
  Object.defineProperty(t, 'nextSibling', {
    configurable: true,
    get() {
      let x = next.call(this);
      while (x && x.__krateHeld) x = next.call(x);
      return x;
    },
  });
  t.__krateSpot = host;
  n.__krateHeld = t;
  if (!host.__krateHolds) {
    const kids = domGet('childNodes');
    Object.defineProperty(host, 'childNodes', {
      configurable: true,
      get() {
        return Array.prototype.filter.call(kids.call(this), (x) => !x.__krateHeld);
      },
    });
  }
  host.__krateHolds = (host.__krateHolds || 0) + 1;
}

function free(n) {
  const t = n.__krateHeld;
  if (!t) return;
  const host = t.__krateSpot;
  n.__krateHeld = null;
  if (t.parentNode) t.parentNode.removeChild(t);
  if (!--host.__krateHolds) delete host.childNodes;
}

// Ends the holds a hydration left and tells whether there were any. A node
// still held was not asked for: it leaves the document (the pool keeps it
// for a later render). With keep (the hydration threw) it stays; with peek
// nothing changes.
function settle(slots, keep, peek) {
  let any = false;
  for (const id in slots) {
    const { tpl: t, first, used } = slots[id];
    // The text node of a slot that was not asked for.
    if (first && !used && !keep && !peek) first.remove();
    if (t && t.__krateHeld && !peek) {
      free(t);
      if (!keep && t.parentNode) t.parentNode.removeChild(t);
    }
    for (const n of slots[id].nodes) {
      if (!n.__krateHeld) continue;
      any = true;
      if (peek) continue;
      free(n);
      if (!keep && n.parentNode) n.parentNode.removeChild(n);
    }
  }
  return any;
}

function isIslandHost(n) {
  return n.nodeType === 1 && n.localName === 'krate-island';
}

/** The opening slot markers of a host outside its nested islands. */
function slotMarkers(host, template) {
  const walk = (host.ownerDocument || document).createTreeWalker(host, 129, {
    acceptNode: (n) => (n !== host && isIslandHost(n) ? 2 : 1),
  });
  const opens = [];
  for (let c = walk.nextNode(); c; c = walk.nextNode()) {
    if (c.nodeType === 8 && /^krate-slot:[\w$.]+$/.test(c.data)) opens.push(c);
    else if (template && c.nodeType === 1 && c.localName === 'template' && c.hasAttribute('data-krate-slot')) template(c);
  }
  return opens;
}

/** The marker that ends the slot `id` c opens. */
function slotEnd(c, id) {
  const close = '/krate-slot:' + id;
  let n = c.nextSibling;
  while (n && !(n.nodeType === 8 && n.data === close)) n = n.nextSibling;
  return n;
}

// The server slots of an island host: the nodes between each pair of slot
// markers outside its nested islands, and the templates of the slots it
// did not render. The markers go; the nodes are held.
function serverSlots(host, hydrating) {
  const out = {};
  const opens = slotMarkers(host, (c) => {
    // A slot the server did not render: Preact does not see it.
    if (hydrating) hold(c);
    out[c.getAttribute('data-krate-slot')] = { template: c, tpl: hydrating ? c : null, nodes: [] };
  });
  for (const c of opens) {
    const id = c.data.slice('krate-slot:'.length);
    const n = slotEnd(c, id);
    if (!n) continue;
    const nodes = [];
    for (let x = c.nextSibling; x !== n; x = x.nextSibling) nodes.push(x);
    nodes.forEach(hold);
    const first = hydrating ? document.createTextNode('') : null;
    if (first) c.parentNode.insertBefore(first, c);
    c.parentNode.removeChild(c);
    n.parentNode.removeChild(n);
    out[id] = { nodes, first };
  }
  return out;
}

function take(p) {
  const s = p.slot;
  if (!s) return [];
  if (s.template) {
    if (!s.nodes.length) s.nodes = Array.from(s.template.content.cloneNode(true).childNodes);
    s.template = null;
  }
  if (!s.used) {
    s.used = true;
    return s.nodes;
  }
  return s.nodes.map((n) => n.cloneNode(true));
}

let keySeq = 0;
function nodeKey(n) {
  return n.__krateKey || (n.__krateKey = 'k' + ++keySeq);
}

function place(c) {
  const set = c.__krateSet;
  const v = c.__v;
  const frag = v && v.__k && v.__k[1];
  const kids = frag && frag.__k;
  let moved = false;
  if (!set || !kids) return;
  for (let i = 0; i < set.length; i++) {
    // Each node has a keyed fragment holding one text vnode.
    const k = kids[i];
    const t = k && k.__k && k.__k[0];
    const old = t && t.__e;
    if (!old || old === set[i] || !old.parentNode) continue;
    // A held node is where its text node is: it stays, the text node goes.
    if (set[i].__krateHeld !== old || domGet('nextSibling').call(old) !== set[i]) old.parentNode.replaceChild(set[i], old);
    free(set[i]);
    t.__e = set[i];
    k.__e = set[i];
    moved = true;
  }
  for (const n of set) n.__krateScope = c.__krateSlotScope;
  for (let u = frag; moved && u && typeof u.type === 'function'; u = u.__) {
    let first = null;
    for (let i = 0; u.__k && i < u.__k.length && !first; i++) first = u.__k[i] && u.__k[i].__e;
    u.__e = first || null;
    if (u.__c) u.__c.base = u.__e;
  }
}

// Islands whose hydration waits for a promise thrown below their root.
const waitingRoots = [];

// Placement runs from Preact's diffed hook (after the slot's children are in
// the DOM, before paint), not from a layout effect.
let hooked = false;
let renderSeq = 0;
function hooks() {
  if (hooked) return;
  hooked = true;
  const { diffed, __b: diff, __e: caught } = options;
  // A promise thrown below the root of an island whose hydration is not
  // over (Preact's _catchError, mangled __e): the island waits for it.
  options.__e = (e, v, o, i) => {
    if (e && e.then && waitingRoots.length) {
      let top = v;
      while (top && top.__) top = top.__;
      for (const w of waitingRoots) {
        if (w.host.__k !== top) continue;
        w.n++;
        const seen = () => setTimeout(() => {
          if (!--w.n && w.done) w.done();
        }, 0);
        Promise.resolve(e).then(seen, seen);
      }
    }
    return caught(e, v, o, i);
  };
  // A slot renders whenever the island around it does: Preact skips a vnode
  // it rendered before (the props pass the same one). A new _original
  // (mangled __v) makes it render.
  options.__b = (v) => {
    if (v.type === Slot) v.__v = --renderSeq;
    if (diff) diff(v);
  };
  options.diffed = (v) => {
    if (v.type === Slot && v.__c) place(v.__c);
    if (diffed) diffed(v);
  };
}

function Slot(p, map) {
  const c = this;
  const s = p.scope;
  const f = forwarded(map);
  s.ctx = map;
  const keep = {};
  for (const e of f) keep[e.k] = 1;
  const kept = s.vals.filter((e) => keep[e.k]);
  if (kept.length !== s.vals.length) scopeSet(s, kept);
  if (c.__krateFor !== p.slot) {
    const prev = c.__krateSet;
    const next = take(p);
    const same = prev && prev.length === next.length && next.every((n, i) => n === prev[i] && n.isConnected);
    c.__krateSet = next;
    c.__krateFor = p.slot;
    if (!same) c.__krateGen = (c.__krateGen || 0) + 1;
  }
  c.__krateSlotScope = s;
  // The text is not empty: Preact reads empty old props as none.
  const texts = c.__krateSet.map((n) => h(Fragment, { key: nodeKey(n) }, ' '));
  return ['', h(Fragment, { key: 'n' + c.__krateGen }, texts)].concat(f.map((e) => h(Watch, { key: e.k, k: e.k, c: e.c, s })));
}

function Watch(p) {
  scopePut(p.s, p.k, useContext(p.c));
  return null;
}

function ScopeRoot(p) {
  const map = p.map;
  this.getChildContext = () => map;
  return p.children;
}

// A client layout can pass a Krate element through a package provider.
// Materialize it once under the current owner and let Slot place its nodes.
const clientSlots = new WeakMap();

/** Whether v is a Krate element: a node this tree places, not data. */
function isElement(v) {
  return v.__ka === 1 && typeof v.mount === 'function';
}

function isPlain(v) {
  return v && typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype;
}

// The Krate elements among the props, by the id of the slot the build gave
// each: `$` and the path to it (slotted_js in krate-ir).
function elements(v, path, out) {
  if (Array.isArray(v)) v.forEach((x, i) => elements(x, path + '.' + i, out));
  else if (isPlain(v)) {
    if (isElement(v)) out[path] = v;
    else for (const k in v) elements(v[k], path ? path + '.' + k : '$' + k, out);
  }
  return out;
}

// Binds the elements among the props to the markup the build rendered for
// them, where it is. Before the nodes are held: the elements may add
// markers of their own to them.
function adoptElements(host, raw) {
  const found = {};
  let all;
  for (const c of slotMarkers(host)) {
    if (!c.data.startsWith('krate-slot:$')) continue;
    const id = c.data.slice('krate-slot:'.length);
    const v = (all ||= elements(raw, '', {}))[id];
    const end = slotEnd(c, id);
    if (!v || typeof v.adopt !== 'function' || !end || found[id]) continue;
    const at = { parent: c.parentNode, next: c.nextSibling, end };
    v.adopt(at);
    for (let n = at.next; n && n !== end; ) {
      const next = n.nextSibling;
      n.remove();
      n = next;
    }
    found[id] = v;
  }
  return found;
}

// The server renders a Head as an element where the island has it; the browser
// renders nothing there. Preact starts at the first node of the parent: with
// that element first, it put the node after it, the whole page for a provider
// in a layout, in the document again, and every animation started over.
function dropHeads(host) {
  for (const n of host.querySelectorAll('krate-head')) {
    if (n.parentNode.closest('krate-island') === host) n.remove();
  }
}

/** Props with each slot reference made a slot vnode. */
function revive(v) {
  if (Array.isArray(v)) return v.map(revive);
  if (isPlain(v)) {
    if (isElement(v)) {
      hooks();
      let slot = clientSlots.get(v);
      if (!slot) {
        const node = v.mount();
        slot = { nodes: node.nodeType === 11 ? Array.from(node.childNodes) : [node] };
        clientSlots.set(v, slot);
      }
      return h(Slot, { slot, scope: { ctx: null, vals: [], subs: [] } });
    }
    if (typeof v.__krateSlotRef === 'string') {
      hooks();
      return h(Slot, { slot: pool && pool[v.__krateSlotRef], scope: { ctx: null, vals: [], subs: [] } });
    }
    const out = {};
    for (const k in v) out[k] = revive(v[k]);
    return out;
  }
  return v;
}

/**
 * Mounts an island component into its host, hydrating server content.
 *
 * Preact numbers useId() from P0-0 in every root, so islands would repeat
 * each other's ids. The root takes the mask its server render used (the
 * island id and the use's ordinal, data-id-prefix when not the first use),
 * shared by every render into the host so the counter continues.
 *
 * An island in a slot of another mounts under the providers above that
 * slot (the slot's legacy context map), so it shares their state. The
 * handle's ready settles once the islands in its slots can mount: after a
 * hydration that waited for a promise thrown below the root.
 */
export function mountWith(Island, host, raw) {
  const mask = (host.__krateMask ||= [
    host.getAttribute('data-id-prefix') || host.getAttribute('data-island') + '-0',
    0,
  ]);
  if (host.hasAttribute('data-ssr')) dropHeads(host);
  const adopted = host.hasAttribute('data-ssr') ? adoptElements(host, raw) : {};
  let slots = serverSlots(host, host.hasAttribute('data-ssr'));
  for (const id in adopted) if (slots[id]) clientSlots.set(adopted[id], slots[id]);
  const swaps = (host.__krateSlots ||= {});
  swaps.__preact = {
    swap(incoming, morph) {
      const oldSlots = slots;
      const nextSlots = serverSlots(incoming, false);
      const newNodes = new Set();
      for (const id of Object.keys(nextSlots)) {
        const entry = nextSlots[id];
        if (entry.nodes.length) {
          const src = document.createDocumentFragment();
          for (const n of entry.nodes) src.appendChild(n);
          const dst = document.createElement('div');
          morph(dst, src);
          entry.nodes = [...dst.childNodes];
          for (const n of entry.nodes) newNodes.add(n);
        }
      }
      for (const id of Object.keys(oldSlots)) {
        for (const n of oldSlots[id].nodes) {
          if (newNodes.has(n)) continue;
          if (isIslandHost(n)) {
            if (n.__krateHandle && !n.__krateKeep) {
              n.__krateHandle.unmount();
              delete n.__krateHandle;
              delete n.__krateStarted;
            }
          } else if (n.nodeType === 1) {
            for (const h of n.querySelectorAll('krate-island')) {
              if (h.__krateHandle && !h.__krateKeep) {
                h.__krateHandle.unmount();
                delete h.__krateHandle;
                delete h.__krateStarted;
              }
            }
          }
        }
      }
      slots = nextSlots;
      host.__krateSlotsSwapped = true;
    },
  };
  const props = (p) => {
    pool = slots;
    try {
      return revive(p);
    } finally {
      pool = null;
    }
  };
  const tree = (p) => {
    let node = h(Boundary, { host }, h(Suspense, { fallback: null }, h(Island, props(p))));
    const scope = scopeOf(host);
    if (scope && scope.ctx) node = h(ScopeRoot, { map: scope.ctx }, node);
    node.__m = mask;
    return node;
  };
  let ready;
  if (host.hasAttribute('data-ssr')) {
    const w = { host, n: 0, done: null };
    waitingRoots.push(w);
    const over = (keep) => {
      waitingRoots.splice(waitingRoots.indexOf(w), 1);
      settle(slots, keep);
    };
    // useSyncExternalStore reads its server snapshot meanwhile.
    options.__krateHydrating = true;
    try {
      hydrate(tree(raw), host);
    } catch (e) {
      over(true);
      throw e;
    } finally {
      options.__krateHydrating = false;
    }
    if (w.n && settle(slots, false, true)) {
      ready = new Promise((r) => {
        w.done = () => {
          over();
          r();
        };
      });
    } else over();
  } else {
    host.textContent = '';
    render(tree(raw), host);
  }
  return {
    ready,
    update(p) {
      render(tree(p), host);
    },
    unmount() {
      if (host.__krateSlots) delete host.__krateSlots.__preact;
      render(null, host);
    },
  };
}
