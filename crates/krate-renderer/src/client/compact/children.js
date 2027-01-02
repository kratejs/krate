import { el, init, refs } from 'krate:compact';
import { spread } from 'krate:compact-spread';

// Code that looks into markup.

export const isValidElement = (v) => !!v && typeof v === 'object' && !!(v.tag || v.type);

export function cloneElement(v, props, ...children) {
  if (!isValidElement(v)) return v;
  if (v.type) return el(v.type, spread(v.props, props, children.length ? { children: children.length > 1 ? children : children[0] } : null));
  const own = props && Object.prototype.hasOwnProperty.call(props, 'children');
  return { ...v, props: spread(v.props, props), children: children.length ? children : own ? [props.children] : v.children };
}

const flat = (v) => [v].flat(Infinity);
const empty = (v) => v == null || typeof v === 'boolean';
const listed = (v) => (v == null ? [] : flat(v).map((c) => (empty(c) ? null : c)));
const shown = (v) => flat(v).filter((c) => !empty(c));

export const Children = {
  map: (v, fn, self) => (v == null ? v : listed(v).flatMap((c, i) => shown(fn.call(self, c, i)))),
  forEach: (v, fn, self) => listed(v).forEach((c, i) => fn.call(self, c, i)),
  count: (v) => listed(v).length,
  toArray: shown,
  only(v) {
    if (!isValidElement(v)) throw new Error('React.Children.only expected to receive a single React element child.');
    return v;
  },
};

/** asChild: the one child with these props merged in, as Radix does. */
export function Slot(props) {
  let child = props.children;
  let all;
  let index;
  for (let i = 0; i < 8 && child; i++) {
    if (child.read) child = child.read();
    else if (Array.isArray(child)) {
      const nodes = shown(child);
      const at = nodes.findIndex((c) => c.type?.__krateSlottable);
      if (at === -1) child = nodes.find((c) => isValidElement(c) || c.read);
      else {
        all = nodes;
        index = at;
        child = nodes[at].props.children;
      }
    } else if (child.type?.__krateSlottable) child = child.props.children;
    else break;
  }
  if (!isValidElement(child)) return null;
  const theirs = child.props || {};
  const merged = {};
  for (const key of Object.keys(props)) {
    const v = props[key];
    const own = theirs[key];
    if (key === 'children') continue;
    if (key === 'class' || key === 'className') {
      const name = 'class' in theirs || !('className' in theirs) ? 'class' : 'className';
      const last = theirs[name];
      merged[name] = () => [init(v), init(last)].filter(Boolean).join(' ');
    } else if (key === 'ref') merged.ref = own && v && own !== v ? refs(own, v) : own || v;
    else if (/^on[A-Z]/.test(key) && typeof v === 'function' && typeof own === 'function') {
      merged[key] = (...args) => {
        own(...args);
        if (!args[0]?.defaultPrevented) v(...args);
      };
    } else if (key === 'style' && own && v && typeof init(v) === 'object') merged.style = () => ({ ...init(v), ...init(own) });
    else if (!(key in theirs)) merged[key] = v;
  }
  if (!all) return cloneElement(child, merged);
  all.splice(index, 1, ...shown(child.type ? theirs.children : child.children));
  return cloneElement(child, merged, ...all);
}
