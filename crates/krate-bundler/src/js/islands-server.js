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

/** The error a value that cannot cross to the browser raises. */
function refuse(path, what, hint) {
  const where = path ? ` (at ${path})` : '';
  return new Error(`[KR8018] ${what} cannot be passed from a server component to a client island${where}. ${hint}`);
}

function check(v, path, seen = new Set()) {
  if (v === null || v === undefined) return;
  switch (typeof v) {
    case 'string':
    case 'boolean':
      return;
    case 'number':
      if (!Number.isFinite(v)) throw refuse(path, String(v), 'Pass a finite number, or a string.');
      return;
    case 'function':
      throw refuse(path, 'A function', 'Event handlers and callbacks belong to client components: define them inside the island.');
    case 'object':
      break;
    default:
      throw refuse(path, `A ${typeof v}`, 'Pass plain data: strings, numbers, booleans, null, arrays and plain objects.');
  }
  if (seen.has(v)) throw refuse(path, 'A circular structure', 'Pass a tree of plain data.');
  seen.add(v);
  if (Array.isArray(v)) {
    for (let i = 0; i < v.length; i++) check(v[i], `${path}[${i}]`, seen);
    seen.delete(v);
    return;
  }
  const proto = Object.getPrototypeOf(v);
  if (proto !== Object.prototype && proto !== null) {
    const name = (proto && proto.constructor && proto.constructor.name) || 'An object with a prototype';
    throw refuse(path, name, 'Pass plain data: convert it to a string, number or plain object first.');
  }
  for (const k of Object.keys(v)) check(v[k], path ? `${path}.${k}` : k, seen);
  seen.delete(v);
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
  const scope = (rt && rt.renderStore && rt.renderStore.getStore()) || noScope;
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

/** An island rendered by a server component, with its server children. */
export function island(id, tier, props, schedule, children) {
  const cap = props();
  // The root's key names the host, for the router to pair it by.
  const key = cap.__key;
  delete cap.__key;
  // The root's props by their names, the bindings the island reads by theirs.
  for (const k of Object.keys(cap)) check(cap[k], k === '__props' ? '' : k);
  const head = { t: tier, c: cap };
  if (schedule) head.s = schedule;
  const safe = String(id).replace(/[^0-9a-f]/g, '');
  const keyAttr = key == null ? '' : ` data-key="${String(key).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;')}"`;
  const open = `<krate-island data-island="${safe}" style="display:contents" data-krate-cap="${attrJSON(head)}"${keyAttr}`;
  // Without server markup the children still go in the host, for the
  // island to place in the browser.
  const bare = () => (children ? [{ __raw: open + SLOT_OPEN }, children(), { __raw: SLOT_CLOSE }] : { __raw: open + '></krate-island>' });
  const render = renderers && renderers[id];
  if (!render) return bare();
  const n = ordinal(id);
  const host = (r) => {
    if (!r || typeof r.html !== 'string') return bare();
    const prefix = r.prefix ? ` data-id-prefix="${String(r.prefix).replace(/[^0-9a-zA-Z_-]/g, '')}"` : '';
    return { __raw: `${open} data-ssr=""${prefix}>${r.html}</krate-island>` };
  };
  const fail = (e) => {
    console.warn(`[krate] island ${safe} is rendered in the browser only: ${(e && e.message) || e}`);
    return host(null);
  };
  try {
    const r = render(cap, n, children);
    return r && typeof r.then === 'function' ? r.then(host, fail) : host(r);
  } catch (e) {
    return fail(e);
  }
}
