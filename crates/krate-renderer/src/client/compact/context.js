import { bag, dyn, el, end, own, krateGetOwner, place, within } from 'krate:compact';

// Context. What is around a place is a list, innermost first.

export function context(value) {
  const ctx = { value, $$typeof: Symbol.for('react.context') };
  ctx.use = ctx.useContext = () => useContext(ctx)();
  ctx.Provider = (props) => provide(ctx, () => props.value, () => props.children);
  return ctx;
}

export const provide = (ctx, get, build) => ({
  place(c) {
    const at = bag();
    at.given = { ctx, get, up: at.given };
    own(() => {
      at.dead = true;
      end(at);
    });
    within(at, () => place(build(), c));
  },
});

export function useContext(ctx) {
  let at = krateGetOwner()?.given;
  while (at && at.ctx !== ctx) at = at.up;
  return at ? at.get : () => ctx && ctx.value;
}

export function consumer(ctx, render) {
  const get = useContext(ctx);
  return dyn(() => (typeof render === 'function' ? render(get()) : null));
}

// `<X.Provider>` and `X.use()` where X is not known to be a context.
const isContext = (x) => !!x && /context/.test(String(x.$$typeof));

export const provider = (x, props) => isContext(x)
  ? provide(x, () => props.value, () => props.children)
  : el(x.Provider, props);

export const consumerPart = (x, props) => isContext(x) ? consumer(x, props.children) : el(x.Consumer, props);

export function contextUse(x, method) {
  if (isContext(x)) return useContext(x);
  const v = x[method]();
  return () => v;
}
