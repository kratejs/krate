import { createEffect, h, place, region, setAttr, skip, untrack } from 'krate:compact';

// Elements that the build makes.

const bound = (props) => Object.keys(props).some((key) => key === 'ref' || /^on[A-Z]/.test(key) ||
  Object.getOwnPropertyDescriptor(props, key).get);

// The server's stays as it is when nothing about it can change.
const built = (props, tag, make, bind) => ({
  place(c) {
    skip(c);
    const n = c.next;
    if (c.again || !n || n === c.end || n.localName !== tag) return place(make(), c);
    c.next = n.nextSibling;
    if (!bound(props)) return;
    if (bind) return bind(n);
    n.remove();
    place(make(), c);
  },
});

export function image(props) {
  const attrs = {};
  for (const name of Object.keys(props)) {
    if (/^(priority|quality|placeholder|blurDataURL|loader|unoptimized|fill|layout|objectFit|objectPosition|lazyBoundary|lazyRoot|onLoadingComplete|children)$/.test(name)) continue;
    if (name === 'src') attrs.src = () => props.src?.src ?? props.src;
    else if (name === 'ref' || /^on[a-z]/i.test(name)) attrs[name] = props[name];
    else attrs[name] = () => props[name];
  }
  if (!('fetchpriority' in props || 'fetchPriority' in props)) attrs.fetchpriority = () => (props.priority ? 'high' : null);
  if (!('loading' in props)) attrs.loading = () => (props.priority ? null : 'lazy');
  if (!('decoding' in props)) attrs.decoding = () => (props.priority ? null : 'async');
  return built(props, 'picture', () => h('img', attrs));
}

export function syntaxHighlight(props) {
  const text = () => String(props.children ?? '').trim();
  const pre = {
    class: () => (props.lang ? 'chroma' : null),
    'data-highlight-lines': () => props.highlight || null,
  };
  const code = { class: () => (props.lang ? 'language-' + props.lang : null) };
  return built(props, 'pre', () => h('pre', pre, h('code', code, text)), (n) => {
    const inner = n.querySelector('code');
    if (!inner) return;
    for (const key in pre) createEffect(() => setAttr(n, key, pre[key]()));
    createEffect(() => setAttr(inner, 'class', code.class()));
    let last;
    createEffect(() => {
      const now = text();
      // Keep highlighted tokens until the source changes.
      if (last !== now && (last !== undefined || !inner.childElementCount)) inner.textContent = now;
      last = now;
    });
  });
}

function iconOf(props, find) {
  const make = (asset) => {
    if (!asset) return h('span', {});
    const attrs = { ...asset[0] };
    for (const key of Object.keys(props)) {
      if (key === 'name' || key === 'children') continue;
      const get = key === 'ref' || /^on[a-z]/i.test(key) ? props[key] : () => props[key];
      if (key === 'size') attrs.width = attrs.height = get;
      else attrs[key] = get;
    }
    attrs.dangerouslySetInnerHTML = { __html: asset[1] };
    return h('svg', attrs);
  };
  return {
    place(c) {
      skip(c);
      const n = c.next;
      const sent = !c.again && n && n !== c.end && (n.localName === 'svg' || n.localName === 'span');
      if (sent && !bound(props)) {
        c.next = n.nextSibling;
        if (n.localName === 'svg' || !find(props.name)) return;
      }
      // An empty span stands for an icon the build did not know.
      if (sent && n.localName === 'span' && untrack(() => find(props.name))) {
        c.next = n.nextSibling;
        n.remove();
      }
      place(bound(props) ? region(() => find(props.name), make) : make(find(props.name)), c);
    },
  };
}

// The build puts an icon in place of its name, or a page's entry fills the
// table.
const written = (name) => (name && typeof name === 'object' ? name : undefined);
export const iconAssets = new Map();

export const icon = (props) => iconOf(props, written);
export const iconNamed = (props) => iconOf(props, (name) => written(name) || iconAssets.get(name));
