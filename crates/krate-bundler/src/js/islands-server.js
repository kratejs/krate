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

/** An island rendered by a server component. */
export function island(id, tier, props, schedule) {
  const cap = props();
  // The root's props by their names, the bindings the island reads by theirs.
  for (const k of Object.keys(cap)) check(cap[k], k === '__props' ? '' : k);
  const head = { t: tier, c: cap };
  if (schedule) head.s = schedule;
  return {
    __raw:
      `<krate-island data-island="${String(id).replace(/[^0-9a-f]/g, '')}" style="display:contents"` +
      ` data-krate-cap="${attrJSON(head)}"></krate-island>`,
  };
}
