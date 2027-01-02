import { createEffect, dyn, edit, h, marked, own, place, setAttr, setLink, untrack } from 'krate:compact';
import { LINK_OPTIONS, linkMarks, linkRoute } from 'krate:dist/link.js';
import { krateAttachRef } from 'krate:dist/refs.js';

const FIELDS = true;
const LINKS = true;

// Props, and elements that take them as they come.

// Keys and values are those of the sources when they are read.
function view(parts, omit = []) {
  const source = (key) => {
    if (omit.includes(key)) return;
    for (let i = parts.length - 1; i >= 0; i--) {
      const part = parts[i]();
      if (part != null && Object.prototype.propertyIsEnumerable.call(part, key)) return part;
    }
  };
  return new Proxy({}, {
    get: (_, key) => source(key)?.[key],
    has: (_, key) => source(key) !== undefined,
    ownKeys: () => [...new Set(parts.flatMap((read) => Object.keys(read() ?? {})))].filter((k) => !omit.includes(k)),
    getOwnPropertyDescriptor: (_, key) => source(key) === undefined
      ? undefined
      : { configurable: true, enumerable: true, get: () => source(key)?.[key] },
  });
}

export const spread = (...parts) => view(parts.map((part) => () => part));
export const liveProps = (get) => view([get]);
export const rest = (src, omit) => view([() => src], omit);

/** <Link> as a value: the anchor that the compiler writes for the others. */
export function Link(props) {
  const attrs = {};
  for (const key of Object.keys(props)) {
    if (key === 'children' || LINK_OPTIONS.includes(key)) continue;
    const read = () => {
      const v = props[key];
      return key === 'href' && typeof v === 'string' && props.basePath !== false ? linkRoute(v) : v;
    };
    attrs[key] = Object.getOwnPropertyDescriptor(props, key).get && !/^(on|ref$)/.test(key) ? read : read();
  }
  return h('a', Object.assign(attrs, linkMarks(props)), props.children);
}

function applySpread(n, props) {
  let last = {};
  let detach;
  own(() => detach && detach());
  createEffect(() => {
    const next = {};
    for (const key of Object.keys(props)) {
      if (/^(children|key|dangerouslySetInnerHTML)$/.test(key)) continue;
      const v = props[key];
      // A function here is what the form submits to.
      if (typeof v === 'function' && /^(a|formA)ction$/.test(key)) {
        n.__cFormAction = () => props[key];
        for (const name of [key.toLowerCase(), key === 'action' ? 'method' : 'formmethod', 'data-krate-action']) n.removeAttribute(name);
        continue;
      }
      next[key] = typeof v === 'function' && key !== 'ref' && !/^on[a-z]/i.test(key) ? v() : v;
    }
    untrack(() => {
      for (const key in { ...last, ...next }) {
        if (key in last && Object.is(last[key], next[key])) continue;
        if (LINKS && key === 'href' && (marked(next) || (n.hasAttribute('data-krate-link') && !('data-krate-no-base' in next)))) setLink(n, next[key]);
        else if (key !== 'ref') setAttr(n, key, next[key]);
        else {
          if (detach) detach();
          detach = next.ref && krateAttachRef(n, next.ref, undefined, 'now');
        }
      }
    });
    last = next;
  });
}

export const spreadEl = (parts, tag, props, ...children) => ({
  place(c) {
    const more = spread(...parts);
    const n = h(tag, props, ...(children.length || !('children' in more) ? children : [dyn(() => more.children)]));
    n.then = (node) => {
      const back = FIELDS && edit(node);
      applySpread(node, more);
      if (back) back();
    };
    place(n, c);
  },
});

export const spreadRef = (...parts) => (n) => {
  if (n) applySpread(n, spread(...parts));
};
