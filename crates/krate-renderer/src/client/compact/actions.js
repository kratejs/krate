// Forms that submit to functions. The module this imports listens on the
// document.

import { createEffect, createSignal, refs, setAttr, untrack } from 'krate:compact';
import { __krateActionState, __krateBindFormAction, __krateFormStatusMount, __krateOptimistic } from 'krate:dist/actions.js';

/** A function form action (`<form action={fn}>`, `formAction={fn}`). */
export const formAction = (get) => (n) => {
  if (!n) return;
  const form = n.localName === 'form';
  const method = form ? 'method' : 'formmethod';
  let saved;
  createEffect(() => {
    const v = get();
    if (typeof v === 'function') {
      if (saved === undefined) saved = n.getAttribute(method);
      __krateBindFormAction(n, get);
      return;
    }
    if (saved != null) n.setAttribute(method, saved);
    saved = undefined;
    setAttr(n, form ? 'action' : 'formaction', typeof v === 'string' ? v : null);
  });
};

/** useActionState */
export function actionState(action, initial) {
  const [state, setState] = createSignal(initial);
  const [pending, setPending] = createSignal(false);
  return [state, __krateActionState(action, state, (v) => setState(() => v), setPending), pending];
}

/** useOptimistic */
export function optimistic(base, update) {
  const [value, setValue] = createSignal(untrack(base));
  return [value, __krateOptimistic(base, (v) => setValue(() => v), update)];
}

const IDLE = Object.freeze({ pending: false, data: null, method: null, action: null });

/** useFormStatus: of the form the component's element is in. */
export function formStatus() {
  const [status, setStatus] = createSignal(IDLE);
  status.ref = (n) => (n ? __krateFormStatusMount(n, { status: setStatus }) : undefined);
  return status;
}

export function withStatus(v, status) {
  if (!v || !v.tag) return v;
  const prev = v.props && v.props.ref;
  return { ...v, props: { ...v.props, ref: prev ? refs(prev, status.ref) : status.ref } };
}
