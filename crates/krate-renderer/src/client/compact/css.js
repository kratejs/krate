import { createSignal } from 'krate:compact';

// The state of CSS signals. A style sheet does what these say.

const marks = (o) => {
  for (const kind of ['trigger', 'panel', 'close']) o[kind] = (value) => ({ 'data-krate-scope': kind, value });
  return o;
};

export function createCSSChoice(value) {
  const o = marks(createSignal(value));
  const [get] = o;
  o.current = get;
  o.is = (v) => get() === v;
  o.on = () => !!get();
  o.off = () => !get();
  return o;
}
export const createCSSToggle = createCSSChoice;
export const createCSSGroup = createCSSChoice;
export const createCSSRange = createCSSChoice;

export function createCSSFlags(names) {
  const all = {};
  for (const name of names) all[name] = createSignal(false)[0];
  const o = marks([all, () => {}]);
  o.is = (name) => all[name]?.() ?? false;
  return o;
}
