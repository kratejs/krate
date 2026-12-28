// Island hosts in Krate pages ("krate:islands").
//
// An island is a <krate-island data-island=ID> element. The server writes
// it with the island's server-rendered content (data-ssr) or a fallback;
// the page's code adopts it in place and the island's tier entry mounts
// into it when loaded. Props are a getter: it runs in an effect, so the
// island re-renders with new props when the signals it reads change.

import { createEffect, createSignal, disposeNode, insertAt, krateGetOwner, krateHosted, krateSetOwner, krateTrackNode, untrack } from 'krate:runtime';

let entries = {};
// Islands a router swap brought in before the new page's entry set its
// loaders: they start with them.
let waiting = [];

/** The loaders of the page's island entries, by tier. */
export function setIslandEntries(e) {
  entries = e;
  const now = waiting;
  waiting = [];
  for (const run of now) run();
}

function host(id) {
  const h = document.createElement('krate-island');
  h.setAttribute('data-island', id);
  h.style.display = 'contents';
  return h;
}

function start(id, tier, props, node, schedule) {
  const owner = krateGetOwner();
  const load = entries[tier];
  if (!load) return;
  let gone = false;
  let handle = node.__krateHandle;
  let cancel;
  let stop;
  krateTrackNode(node, () => {
    gone = true;
    cancel?.();
    stop?.();
    if (!node.__krateKeep) {
      handle?.unmount();
      delete node.__krateHandle;
    }
  });
  // The island may load after the effect that placed it has ended.
  const run = krateHosted((m) => {
    if (gone) return;
    const p = krateSetOwner(owner);
    try {
      stop = createEffect(() => {
        const next = props();
        untrack(() => {
          if (handle) handle.update(next);
          else node.__krateHandle = handle = m.mount(id, node, next);
          if (tier !== 'krate') Promise.resolve(handle && handle.ready).then(() => nested(node));
        });
      });
    } finally {
      krateSetOwner(p);
    }
  });
  const mount = () => (handle ? run() : load().then(run));
  if (handle) mount();
  else if (schedule === 'idle' && window.requestIdleCallback) {
    const task = requestIdleCallback(mount, { timeout: 2000 });
    cancel = () => cancelIdleCallback(task);
  } else if (schedule === 'idle') {
    const task = setTimeout(mount, 1);
    cancel = () => clearTimeout(task);
  } else if (schedule === 'visible' && window.IntersectionObserver) {
    const observer = new IntersectionObserver((records) => {
      if (!gone && records.some((r) => r.isIntersecting)) {
        observer.disconnect();
        mount();
      }
    });
    // The host uses display:contents, so observe rendered children.
    const targets = Array.from(node.children);
    if (!targets.length) {
      node.style.display = 'block';
      targets.push(node);
    }
    for (const target of targets) observer.observe(target);
    cancel = () => observer.disconnect();
  } else mount();
}

const ERR_CTORS = {
  Error,
  EvalError,
  RangeError,
  ReferenceError,
  SyntaxError,
  TypeError,
  URIError,
};

function decodeValue(v) {
  if (v === null || typeof v !== 'object') return v;
  if (Array.isArray(v)) return v.map(decodeValue);
  if (typeof v.$k === 'string') {
    switch (v.$k) {
      case 'D': return v.v === null ? new Date(NaN) : new Date(v.v);
      case 'N': return v.v === 'NaN' ? NaN : v.v === 'Infinity' ? Infinity : v.v === '-Infinity' ? -Infinity : -0;
      case 'B': return BigInt(v.v);
      case 'R': return new RegExp(v.s, v.f);
      case 'U': return new URL(v.v);
      case 'P': return new URLSearchParams(v.v);
      case 'M': return new Map(v.v.map(([ek, ev]) => [decodeValue(ek), decodeValue(ev)]));
      case 'S': return new Set(v.v.map(decodeValue));
      case 'A': {
        const bound = Array.isArray(v.b) ? v.b : [];
        const base = v.u ? v.u.split('?')[0] : `/__krate/action/${v.id}`;
        const fn = async (...args) => {
          const all = [...bound, ...args];
          const last = all.length ? all[all.length - 1] : null;
          let res;
          if (typeof FormData !== 'undefined' && last instanceof FormData) {
            const fd = new FormData();
            last.forEach((val, key) => fd.append(key, val));
            if (all.length > 1) fd.append('__krate_args', JSON.stringify(all.slice(0, -1)));
            res = await fetch(base, { method: 'POST', body: fd, headers: { 'x-krate-action': '1' } });
          } else {
            res = await fetch(base, {
              method: 'POST',
              body: JSON.stringify({ args: all }),
              headers: { 'content-type': 'application/json', 'x-krate-action': '1' },
            });
          }
          const env = await res.json();
          if (env && env.redirect) {
            window.location.assign(env.redirect);
            return;
          }
          if (!env || !env.ok) {
            throw new Error((env && env.error && (env.error.message || env.error)) || `Action failed (${res.status})`);
          }
          return env.result;
        };
        fn.actionUrl = v.u || base;
        fn.$$krateAction = v.id;
        fn.$$krateBound = bound;
        fn.$$krateFormURL = fn.actionUrl;
        return fn;
      }
      case 'E': {
        const Ctor = ERR_CTORS[v.n] || Error;
        const err = new Ctor(v.m);
        if (v.n) err.name = v.n;
        if (v.p) {
          for (const k of Object.keys(v.p)) err[k] = decodeValue(v.p[k]);
        }
        if ('c' in v) err.cause = decodeValue(v.c);
        return err;
      }
      case 'T': {
        const Ctor = globalThis[v.t];
        if (typeof Ctor === 'function') {
          return new Ctor(v.t === 'BigInt64Array' || v.t === 'BigUint64Array' ? v.v.map(BigInt) : v.v);
        }
        return v.v;
      }
      case 'Tm': {
        const T = globalThis.Temporal && globalThis.Temporal[v.t];
        return T && typeof T.from === 'function' ? T.from(v.v) : v.v;
      }
      case 'O': {
        const out = {};
        for (const k of Object.keys(v.v)) {
          const val = decodeValue(v.v[k]);
          if (k === '__proto__') Object.defineProperty(out, k, { value: val, enumerable: true, writable: true, configurable: true });
          else out[k] = val;
        }
        return out;
      }
    }
  }
  const out = {};
  for (const k of Object.keys(v)) {
    const val = decodeValue(v[k]);
    if (k === '__proto__') Object.defineProperty(out, k, { value: val, enumerable: true, writable: true, configurable: true });
    else out[k] = val;
  }
  return out;
}

/** Parses a `data-krate-cap` attribute, reviving Dates, Errors, Maps, etc. */
export function parseCap(raw) {
  const d = JSON.parse(raw);
  if (d && typeof d === 'object' && 'c' in d) d.c = decodeValue(d.c);
  return d;
}

/**
 * Starts the islands in the slots of a Preact or React island host (the
 * server parts of a server component's client island), once it mounted:
 * they find their nodes placed and the context of the slot around them.
 */
function nested(node) {
  if (!node.isConnected) return;
  for (const h of node.querySelectorAll('krate-island[data-krate-cap]')) {
    if (!h.parentElement || h.parentElement.closest('krate-island') !== node) continue;
    const text = h.getAttribute('data-krate-cap');
    if (!h.__krateStarted) {
      h.__krateStarted = true;
      h.__krateCap = text;
      const d = parseCap(text);
      start(h.getAttribute('data-island'), d.t, () => (d.t === 'krate' ? d : d.c), h, d.s);
    } else if (h.__krateCap !== text || h.__krateSlotsSwapped) {
      h.__krateSlotsSwapped = false;
      h.__krateCap = text;
      const d = parseCap(text);
      h.__krateHandle?.update(d.t === 'krate' ? d : d.c);
      if (d.t !== 'krate') Promise.resolve(h.__krateHandle && h.__krateHandle.ready).then(() => nested(h));
    }
  }
}

/** An island of the page: adopts its server host or creates one. */
export function island(id, tier, props, schedule) {
  return {
    __ka: 1,
    mount() {
      const h = host(id);
      start(id, tier, props, h, schedule);
      return h;
    },
    adopt(c) {
      const n = c.next;
      if (n && n.nodeType === 1 && n.localName === 'krate-island' && n.getAttribute('data-island') === id) {
        c.next = n.nextSibling;
        start(id, tier, props, n, schedule);
        return;
      }
      const h = host(id);
      if (c.next && c.next.parentNode !== c.parent) c.next = null;
      insertAt(c, h);
      start(id, tier, props, h, schedule);
    },
  };
}

/**
 * Starts an island whose host is already in the document, outside any
 * Krate tree: the islands of a server component (see the async page entry).
 */
export function startHost(id, tier, props, node, schedule) {
  start(id, tier, props, node, schedule);
}


/**
 * The server children of a Krate island's host (the <krate-children> its
 * server component wrote), or null: what the island places where its
 * children go. It is one node, moved and never rebuilt, so what is in it
 * (server markup and islands) keeps its state when the island hides and
 * shows it. Bindings do not dispose inside it; the islands in it end
 * with the host. A router swap that keeps the host gives it the new
 * server children (host.__krateSlots[part or ""].swap).
 */
export function slot(host, part) {
  let el = null;
  for (const c of host.querySelectorAll('krate-children')) {
    if (c.parentElement && c.parentElement.closest('krate-island') === host && c.getAttribute('data-krate-part') === (part ?? null)) {
      el = c;
      break;
    }
  }
  if (!el) return null;
  // Without the island's server markup (or when that markup leaves the
  // children out) nothing claims it in place: it is placed when the
  // island renders its children.
  if (!host.hasAttribute('data-ssr') || el.hasAttribute('hidden')) el.remove();
  const hide = () => Object.defineProperty(el, 'childNodes', { configurable: true, get: () => [] });
  const nodes = () => {
    delete el.childNodes;
    const list = [...el.childNodes];
    hide();
    return list;
  };
  hide();
  const teardown = () => {
    // A host the router keeps keeps its server children.
    if (host.__krateKeep) {
      queueMicrotask(() => krateTrackNode(host, teardown));
      return;
    }
    for (const n of nodes()) disposeNode(n);
  };
  krateTrackNode(host, teardown);
  // The islands in it start where the island first places it, under the
  // component placing it: a context its tree provides reaches them.
  const mine = new WeakSet();
  let owner;
  const startIn = () => {
    const prev = krateSetOwner(owner);
    try {
      for (const h of el.querySelectorAll('krate-island[data-krate-cap]')) {
        if (!h.parentElement || h.parentElement.closest('krate-island, krate-children') !== el) continue;
        const text = h.getAttribute('data-krate-cap');
        const d = parseCap(text);
        const props = d.t === 'krate' ? d : d.c;
        if (!mine.has(h)) {
          mine.add(h);
          h.__krateCap = text;
          start(h.getAttribute('data-island'), d.t, () => props, h, d.s);
        } else if (h.__krateCap !== text) {
          h.__krateCap = text;
          h.__krateHandle?.update(props);
        }
      }
    } finally {
      krateSetOwner(prev);
    }
  };
  let started = false;
  const place = () => {
    el.removeAttribute('hidden');
    if (!started) {
      started = true;
      owner = krateGetOwner();
      startIn();
    }
    return el;
  };
  const swaps = (host.__krateSlots ||= {});
  swaps[part ?? ''] = {
    // `morph(live, next)` puts next's children into live, keeping the
    // kept islands in place, and returns the live nodes it dropped.
    swap(incoming, morph) {
      let next = null;
      for (const c of incoming.querySelectorAll('krate-children')) {
        if (c.parentElement && c.parentElement.closest('krate-island') === incoming && c.getAttribute('data-krate-part') === (part ?? null)) {
          next = c;
          break;
        }
      }
      if (!next) return;
      delete el.childNodes;
      let dropped;
      try {
        dropped = morph(el, next);
      } finally {
        hide();
      }
      for (const n of dropped) disposeNode(n);
      if (started) waiting.push(startIn);
    },
  };
  return {
    __ka: 1,
    mount() {
      return place();
    },
    adopt(c) {
      if (c.next === el) {
        c.next = el.nextSibling;
        place();
        return;
      }
      if (c.next && c.next.parentNode !== c.parent) c.next = null;
      insertAt(c, place());
    },
  };
}

/**
 * The props of a Krate island of a server component: its server props,
 * live (a router swap that keeps the island updates them), and its slot.
 */
export function krateProps(host, cap) {
  const [get, set] = createSignal(cap.c || {});
  const props = { __slot: slot(host) };
  // The server parts in its attributes (`__s0`, ...).
  for (const c of host.querySelectorAll('krate-children[data-krate-part]')) {
    if (c.parentElement && c.parentElement.closest('krate-island') === host) {
      const name = c.getAttribute('data-krate-part');
      props[name] = slot(host, name);
    }
  }
  for (const k of Object.keys(cap.c || {})) {
    Object.defineProperty(props, k, { enumerable: true, get: () => get()[k] });
  }
  return { props, update: (next) => set(next.c || {}) };
}
