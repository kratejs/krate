// The runtime values of `motion` and `m`. The compiler turns `<motion.div>`
// in JSX into a plain element (see internal/motionjsx), so these only run
// for code it cannot see statically, such as `const Tag = motion.div`: they
// render the element in the browser with the runtime's h().

import { __kmRef } from './krate.js';
import { isValidMotionProp } from './node.js';
import { gestureFeatures } from './gesture-features.js';

type AnyProps = Record<string, any>;

function domProps(props: AnyProps): AnyProps {
  const out: AnyProps = {};
  for (const key in props) if (key !== 'children' && key !== 'ref' && !isValidMotionProp(key)) out[key] = props[key];
  return out;
}

function component(tag: any, strict: boolean): (props: AnyProps) => unknown {
  return (props: AnyProps) => {
    const h = (globalThis as unknown as { h?: (tag: any, props: AnyProps | null, ...children: unknown[]) => unknown }).h;
    if (typeof h !== 'function') return null;
    const ref = __kmRef(() => props, props.ref, undefined, typeof tag === 'string' ? tag : 'div', [gestureFeatures], strict);
    return h(tag, { ...domProps(props), ref }, props.children);
  };
}

const cache = new Map<string, unknown>();

function namespace(strict: boolean): any {
  const create = (c: any) => component(c, strict);
  const target = Object.assign((c: any) => create(c), { create });
  return new Proxy(target, {
    get(t, key: string | symbol) {
      if (typeof key !== 'string' || key in t) return (t as any)[key];
      const id = (strict ? 'motion:' : 'm:') + key;
      let c = cache.get(id);
      if (!c) cache.set(id, (c = component(key, strict)));
      return c;
    },
  });
}

export const motionNamespace = /*@__PURE__*/ namespace(true);
export const mNamespace = /*@__PURE__*/ namespace(false);
