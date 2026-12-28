// Island hosts in server components ("krate:islands" in the server bundles
// of async pages).
//
// A server component renders on the server only; its client children are
// islands. Each island call evaluates its props getter here, after the
// component's awaits, checks that the props are plain data (what can cross
// from the server to the browser) and writes the island's empty host with
// its tier, schedule and props as JSON in an attribute:
//
//   <krate-island data-island="ID" style="display:contents"
//     data-krate-cap="{&quot;t&quot;:..,&quot;c&quot;:..}"></krate-island>
//
// The build fills the hosts of prerendered pages with server-rendered
// content; the page's island entry mounts them in the browser.

import { jsx } from '@krate/runtime/server';

/** The error a value that cannot cross to the browser raises. */
function refuse(path, what, hint) {
  const where = path ? ` (at ${path})` : '';
  return new Error(`[KR8018] ${what} cannot be passed from a server component to a client island${where}. ${hint}`);
}

const TYPED_ARRAYS = new Set([
  'Int8Array', 'Uint8Array', 'Uint8ClampedArray',
  'Int16Array', 'Uint16Array', 'Int32Array', 'Uint32Array',
  'Float32Array', 'Float64Array', 'BigInt64Array', 'BigUint64Array',
  'Float16Array',
]);

function encode(v, path, seen = new Set()) {
  if (v === null || v === undefined) return v;
  switch (typeof v) {
    case 'string':
    case 'boolean':
      return v;
    case 'number':
      if (Number.isNaN(v)) return { $k: 'N', v: 'NaN' };
      if (!Number.isFinite(v)) return { $k: 'N', v: v > 0 ? 'Infinity' : '-Infinity' };
      if (Object.is(v, -0)) return { $k: 'N', v: '-0' };
      return v;
    case 'bigint':
      return { $k: 'B', v: v.toString() };
    case 'function':
      if (typeof v.$$krateAction === 'string' && v.$$krateAction) {
        return {
          $k: 'A',
          id: v.$$krateAction,
          u: typeof v.actionUrl === 'string' ? v.actionUrl : '',
          b: Array.isArray(v.$$krateBound) ? v.$$krateBound : [],
        };
      }
      throw refuse(path, 'A function', 'Event handlers and callbacks belong to client components: define them inside the island.');
    case 'object':
      break;
    default:
      throw refuse(path, `A ${typeof v}`, 'Pass plain data: strings, numbers, booleans, null, arrays and plain objects.');
  }
  if (v instanceof Date) {
    return { $k: 'D', v: Number.isNaN(v.getTime()) ? null : v.toISOString() };
  }
  if (v instanceof RegExp) {
    return { $k: 'R', s: v.source, f: v.flags };
  }
  if (v instanceof URL) {
    return { $k: 'U', v: v.href };
  }
  if (v instanceof URLSearchParams) {
    return { $k: 'P', v: v.toString() };
  }
  if (v instanceof String || v instanceof Number || v instanceof Boolean) {
    return encode(v.valueOf(), path, seen);
  }
  if (seen.has(v)) throw refuse(path, 'A circular structure', 'Pass a tree of plain data.');
  seen.add(v);
  try {
    if (v instanceof Error) {
      const props = {};
      for (const k of Object.keys(v)) {
        props[k] = encode(v[k], path ? `${path}.${k}` : k, seen);
      }
      const out = { $k: 'E', n: v.name || 'Error', m: v.message || '' };
      if (Object.keys(props).length) out.p = props;
      if (v.cause !== undefined) out.c = encode(v.cause, path ? `${path}.cause` : 'cause', seen);
      return out;
    }
    if (v instanceof Map) {
      const entries = [];
      let i = 0;
      for (const [ek, ev] of v.entries()) {
        entries.push([encode(ek, `${path}.key[${i}]`, seen), encode(ev, `${path}.val[${i}]`, seen)]);
        i++;
      }
      return { $k: 'M', v: entries };
    }
    if (v instanceof Set) {
      const vals = [];
      let i = 0;
      for (const sv of v.values()) {
        vals.push(encode(sv, `${path}[${i}]`, seen));
        i++;
      }
      return { $k: 'S', v: vals };
    }
    if (ArrayBuffer.isView(v)) {
      const ctor = v.constructor && v.constructor.name;
      if (ctor && TYPED_ARRAYS.has(ctor)) {
        const arr = ctor === 'BigInt64Array' || ctor === 'BigUint64Array'
          ? Array.from(v, (x) => x.toString())
          : Array.from(v);
        return { $k: 'T', t: ctor, v: arr };
      }
    }
    const tag = v[Symbol.toStringTag];
    if (typeof tag === 'string' && tag.startsWith('Temporal.') && typeof v.toString === 'function') {
      return { $k: 'Tm', t: tag.slice('Temporal.'.length), v: v.toString() };
    }
    if (Array.isArray(v)) {
      return v.map((item, i) => encode(item, `${path}[${i}]`, seen));
    }
    const proto = Object.getPrototypeOf(v);
    if (proto !== Object.prototype && proto !== null) {
      if (typeof v.toJSON === 'function') {
        return encode(v.toJSON(), path, seen);
      }
      const name = (proto && proto.constructor && proto.constructor.name) || 'An object with a prototype';
      throw refuse(path, name, 'Pass plain data: convert it to a string, number or plain object first.');
    }
    const out = {};
    for (const k of Object.keys(v)) {
      const val = encode(v[k], path ? `${path}.${k}` : k, seen);
      if (k === '__proto__') Object.defineProperty(out, k, { value: val, enumerable: true, writable: true, configurable: true });
      else out[k] = val;
    }
    if (Object.prototype.hasOwnProperty.call(out, '$k')) {
      return { $k: 'O', v: out };
    }
    return out;
  } finally {
    seen.delete(v);
  }
}

/** JSON for a quoted attribute: "<", ">", "&" and line separators as \u escapes, '"' as &quot;. */
function attrJSON(v) {
  return JSON.stringify(v)
    .replace(/[<>&'\u2028\u2029]/g, (c) => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0'))
    .replace(/"/g, '&quot;');
}

// Request-time renders fill the host with the island's server markup
// (see setIslandRenderers); a build-time prerender leaves it empty and the
// build fills it.
let renderers = null;
const ordinals = new WeakMap();
const noScope = {};

/**
 * The server renderers of the bundle's Preact and React islands, by
 * island id: (props, ordinal) => { html, prefix } (or a promise of it),
 * null when the island stays client-only.
 */
export function setIslandRenderers(r) {
  renderers = r;
}

/** The ordinal of this use of island id in the current render. */
function ordinal(id) {
  const rt = globalThis[Symbol.for('krate.cache.runtime')];
  const req = globalThis[Symbol.for('krate.request.store')];
  const scope = (rt && rt.renderStore && rt.renderStore.getStore()) || (req && req.getStore && req.getStore()) || noScope;
  let m = ordinals.get(scope);
  if (!m) ordinals.set(scope, (m = new Map()));
  const n = m.get(id) || 0;
  m.set(id, n + 1);
  return n;
}

// The server children of a Krate island stay in its host, in a slot the
// island renders where its children go (see slot in islands.js).
const SLOT_OPEN = '><krate-children style="display:contents">';
const SLOT_CLOSE = '</krate-children></krate-island>';

// Server parts of a Preact or React island (JSX a server component hands
// it: its children, a JSX prop) are slots. The island's server render puts
// a placeholder where each goes (<krate-slot data-id>); the slot's server
// markup is rendered in place, after the island, by the page's renderer:
// between <!--krate-slot:ID--> and <!--/krate-slot:ID--> in a Preact
// island, whose mount adopts those nodes where they are, and in a
// <krate-children data-krate-slot> in a React island. A slot the island
// did not render waits in a <template data-krate-slot> in its host. The
// props carry { __krateSlotRef: ID } in its place.
//
// The scope of a slot travels with its markup, as a context value of the
// page's render: the context the island provides there (the Preact legacy
// context map), so the islands nested in it render inside it.
const SCOPE = { _currentValue: null };
function Scoped(p) {
  return p.children;
}
Scoped.__krateForeignProvider = SCOPE;
function InScope(p) {
  const run = Array.isArray(p.children) ? p.children[0] : p.children;
  return run(SCOPE._currentValue);
}
InScope.__krateForeignConsumer = SCOPE;

function isElement(v) {
  return v != null && typeof v === 'object' && 'type' in v && 'props' in v && Array.isArray(v.children);
}
function isSlotValue(v) {
  if (Array.isArray(v)) return v.some(isSlotValue);
  return v != null && typeof v === 'object' && (isElement(v) || '__raw' in v);
}

let slotSeq = 0;
function slotId() {
  slotSeq = (slotSeq + 1) % 1e9;
  return slotSeq.toString(36) + Math.random().toString(36).slice(2, 8);
}

/** Takes the JSX values out of an island's props as slots. */
function takeSlots(cap, slots) {
  const take = (obj) => {
    for (const k of Object.keys(obj)) {
      if (!isSlotValue(obj[k])) continue;
      const id = slotId();
      slots.push({ id, node: obj[k] });
      obj[k] = { __krateSlotRef: id };
    }
  };
  if (cap.__props && typeof cap.__props === 'object') take(cap.__props);
  take(cap);
}

const PLACEHOLDER = /<krate-slot data-id="([0-9a-z]+)"><\/krate-slot>/g;

/** The island's markup with its slots rendered in place, scoped. */
function withSlots(html, slots, tier, scopes, outer) {
  const out = [];
  const byId = new Map(slots.map((s) => [s.id, s]));
  const placed = new Set();
  let last = 0;
  for (const m of html.matchAll(PLACEHOLDER)) {
    const s = byId.get(m[1]);
    if (!s) continue;
    out.push({ __raw: html.slice(last, m.index) });
    last = m.index + m[0].length;
    placed.add(s.id);
    // The scope of a slot: the context the island provides there ({ map,
    // fwd }), or the one around the island.
    const value = (scopes && scopes[s.id]) || outer || null;
    const body = jsx(Scoped, { value, children: s.node });
    if (tier === 'react') out.push({ __raw: `<krate-children style="display:contents" data-krate-slot="${s.id}">` }, body, { __raw: '</krate-children>' });
    else out.push({ __raw: `<!--krate-slot:${s.id}-->` }, body, { __raw: `<!--/krate-slot:${s.id}-->` });
  }
  out.push({ __raw: html.slice(last) });
  out.push(...waiting(slots.filter((s) => !placed.has(s.id)), outer));
  return out;
}

/** Slots the island has not rendered, inert in its host. */
function waiting(slots, outer) {
  const out = [];
  for (const s of slots) {
    out.push({ __raw: `<template data-krate-slot="${s.id}">` }, jsx(Scoped, { value: outer || null, children: s.node }), { __raw: '</template>' });
  }
  return out;
}

/** The markup that holds a part of a Krate island (`name`). */
const partOpen = (name) => `<krate-children style="display:contents" data-krate-part="${name}">`;

/**
 * An island rendered by a server component, with its server children and,
 * for a Krate island, its other server parts (`parts()`: JSX by binding
 * name, each placed in a <krate-children data-krate-part>).
 */
export function island(id, tier, props, schedule, children, parts) {
  const cap = typeof props === "function" ? props() : props;
  // SWR allows pending fallback records. Resolve them in this request,
  // then run the normal plain-data checks on the settled values.
  const value = cap.__props?.value;
  const fallback = value?.fallback;
  if (fallback && Object.getPrototypeOf(fallback) === Object.prototype &&
      Object.values(fallback).some(record => record instanceof Promise)) {
    return jsx(async function ResolveFallback() {
      const entries = await Promise.all(Object.entries(fallback).map(async ([k, v]) => [k, await v]));
      const settled = { ...value, fallback: Object.fromEntries(entries) };
      return island(id, tier, { ...cap, __props: { ...cap.__props, value: settled } }, schedule, children, parts);
    }, {});
  }
  // The root's key names the host, for the router to pair it by.
  const key = cap.__key;
  delete cap.__key;
  const slots = [];
  if (tier !== 'krate') takeSlots(cap, slots);
  // The root's props by their names, the bindings the island reads by theirs.
  const encodedCap = {};
  for (const k of Object.keys(cap)) encodedCap[k] = encode(cap[k], k === '__props' ? '' : k);
  const head = { t: tier, c: encodedCap };
  if (schedule) head.s = schedule;
  const safe = String(id).replace(/[^0-9a-f]/g, '');
  const keyAttr = key == null ? '' : ` data-key="${String(key).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;')}"`;
  const open = `<krate-island data-island="${safe}" style="display:contents" data-krate-cap="${attrJSON(head)}"${keyAttr}`;
  // The island renders where the page's renderer reaches it, in the scope
  // of the slot it is in.
  return jsx(InScope, {
    children: (outer) => {
      // Without server markup the children still go in the host, for the
      // island to place in the browser.
      const scoped = (node) => jsx(Scoped, { value: outer || null, children: node });
      const kids = children && (() => scoped(children()));
      const own = parts ? parts() : null;
      const bare = () => {
        if (own) {
          const out = [{ __raw: open + '>' }];
          if (kids) out.push({ __raw: SLOT_OPEN.slice(1) }, kids(), { __raw: '</krate-children>' });
          for (const k of Object.keys(own)) out.push({ __raw: partOpen(k) }, scoped(own[k]), { __raw: '</krate-children>' });
          out.push({ __raw: '</krate-island>' });
          return out;
        }
        if (kids) return [{ __raw: open + SLOT_OPEN }, kids(), { __raw: SLOT_CLOSE }];
        if (slots.length) return [{ __raw: open + '>' }, ...waiting(slots, outer), { __raw: '</krate-island>' }];
        return { __raw: open + '></krate-island>' };
      };
      // A build-time prerender renders only the islands with slots and
      // those in a slot (the build renders the others with their props).
      const render = renderers && renderers[id];
      const n = render ? ordinal(id) : 0;
      if (!render || (renderers.__slotsOnly && !slots.length && !outer)) return bare();
      const host = (r) => {
        if (!r || typeof r.html !== 'string') return bare();
        const prefix = r.prefix ? ` data-id-prefix="${String(r.prefix).replace(/[^0-9a-zA-Z_-]/g, '')}"` : '';
        const start = `${open} data-ssr=""${prefix}>`;
        if (!slots.length) return { __raw: `${start}${r.html}</krate-island>` };
        return [{ __raw: start }, ...withSlots(r.html, slots, tier, r.scopes, outer), { __raw: '</krate-island>' }];
      };
      const fail = (e) => {
        console.warn(`[krate] island ${safe} is rendered in the browser only: ${(e && e.message) || e}`);
        return host(null);
      };
      try {
        const r = tier === 'krate' ? render(cap, n, kids, own && Object.fromEntries(Object.entries(own).map(([k, v]) => [k, scoped(v)]))) : render(cap, n, outer);
        return r && typeof r.then === 'function' ? r.then(host, fail) : host(r);
      } catch (e) {
        return fail(e);
      }
    },
  });
}
