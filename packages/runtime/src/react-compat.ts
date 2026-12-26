// React 19 APIs that preact/compat lacks, for React-model code that runs on
// Preact: a "use client" module, an island, an npm React library. The
// compiler's island builds re-export these next to everything preact/compat
// provides, as `react` (and `useFormStatus` as `react-dom`).
//
// The module takes the bundle's own compat namespace and Preact `options`, so
// it never imports Preact and stays on the project's single Preact instance.

type AnyFn = (...args: any[]) => any;

export interface FormStatus {
  pending: boolean;
  data: FormData | null;
  method: string | null;
  action: unknown;
}

export interface ReactCompatExtras {
  useOptimistic: AnyFn;
  useActionState: AnyFn;
  useFormState: AnyFn;
  useFormStatus: () => FormStatus;
  requestFormReset: (form: HTMLFormElement) => void;
  use: AnyFn;
  cache: AnyFn;
  useEffectEvent: AnyFn;
  startTransition: AnyFn;
  useTransition: AnyFn;
  useSyncExternalStore: AnyFn;
}

const IDLE: FormStatus = Object.freeze({ pending: false, data: null, method: null, action: null }) as FormStatus;
const EMPTY: readonly unknown[] = Object.freeze([]);

function isThenable(v: any): v is PromiseLike<unknown> {
  return !!v && typeof v.then === 'function';
}

function reportError(err: unknown): void {
  const g = globalThis as { reportError?: (e: unknown) => void };
  if (typeof g.reportError === 'function') g.reportError(err);
  else console.error(err);
}

const SHARED = '__krateReactCompat';

// The redirects server actions followed (see actions.ts).
function redirectCount(): number {
  return ((globalThis as Record<string, unknown>).__krateActionRedirects as number) || 0;
}

/**
 * Builds the additions once per Preact instance: the `react` and `react-dom`
 * modules of a bundle (and of every island chunk) share one action scope and
 * one form-status context.
 */
export function createReactCompatExtras(c: any, options: any): ReactCompatExtras {
  if (options[SHARED]) return options[SHARED] as ReactCompatExtras;
  const extras = build(c, options);
  options[SHARED] = extras;
  return extras;
}

function build(c: any, options: any): ReactCompatExtras {
  const { useState, useRef, useEffect, useLayoutEffect, useCallback, useContext, createContext, createElement } = c;

  // Action scope: optimistic updates stay applied while any transition or
  // form action is pending and are dropped when the last one settles.
  let open = 0;
  const settled = new Set<() => void>();
  const begin = (): (() => void) => {
    open++;
    let done = false;
    return () => {
      if (done) return;
      done = true;
      if (--open === 0) for (const fn of Array.from(settled)) fn();
    };
  };

  function startTransition(fn: () => unknown): void {
    const end = begin();
    let r: unknown;
    try {
      r = fn();
    } catch (err) {
      end();
      throw err;
    }
    if (isThenable(r)) r.then(end, (err) => { end(); reportError(err); });
    else end();
  }

  function useTransition(): [boolean, (fn: () => unknown) => void] {
    const [pending, setPending] = useState(false);
    const start = useCallback((fn: () => unknown) => {
      const end = begin();
      let r: unknown;
      try {
        r = fn();
      } catch (err) {
        end();
        throw err;
      }
      if (!isThenable(r)) {
        end();
        return;
      }
      setPending(true);
      const finish = () => { setPending(false); end(); };
      r.then(finish, (err) => { finish(); reportError(err); });
    }, []);
    return [pending, start];
  }

  function useOptimistic<T, A>(passthrough: T, reducer?: (state: T, action: A) => T): [T, (action: A) => void] {
    const [updates, setUpdates] = useState(EMPTY as readonly A[]);
    useEffect(() => {
      const revert = () => setUpdates(EMPTY as readonly A[]);
      settled.add(revert);
      return () => { settled.delete(revert); };
    }, []);
    let value = passthrough;
    for (const a of updates) value = reducer ? reducer(value, a) : (a as unknown as T);
    const add = useCallback((action: A) => {
      setUpdates((u: readonly A[]) => u.concat([action]));
      // An update made outside any transition is dropped right away.
      if (open === 0) {
        Promise.resolve().then(() => { if (open === 0) setUpdates(EMPTY as readonly A[]); });
      }
    }, []);
    return [value, add];
  }

  // Form actions: a function in `action` or `formAction` is not a URL. The
  // vnode hook keeps it off the element and a document submit listener runs it.
  interface FormBox {
    fn: AnyFn;
    set?: (s: FormStatus) => void;
  }
  type ActionEl = HTMLElement & { __krateForm?: FormBox; __krateFormAction?: AnyFn };
  const StatusCtx = createContext(IDLE);

  function FormScope(props: { box: FormBox; children?: unknown }) {
    const [status, setStatus] = useState(IDLE);
    props.box.set = setStatus;
    return createElement(StatusCtx.Provider, { value: status }, props.children);
  }

  const isPlainAction = (f: unknown): f is AnyFn =>
    typeof f === 'function' && typeof (f as { $$krateAction?: unknown }).$$krateAction !== 'string';

  function withRef(vnode: any, attach: (el: ActionEl) => void): void {
    const orig = vnode.ref;
    vnode.ref = (el: ActionEl | null) => {
      if (el) attach(el);
      if (typeof orig === 'function') orig(el);
      else if (orig && typeof orig === 'object') orig.current = el;
    };
  }

  function onSubmit(e: Event): void {
    const form = e.target as ActionEl | null;
    if (!form || form.tagName !== 'FORM' || e.defaultPrevented) return;
    const submitter = ((e as SubmitEvent).submitter as ActionEl | null) || null;
    const box = form.__krateForm;
    const fn = (submitter && submitter.__krateFormAction) || (box && box.fn);
    if (typeof fn !== 'function') return;
    e.preventDefault();
    let data: FormData;
    try {
      data = submitter ? new FormData(form as unknown as HTMLFormElement, submitter) : new FormData(form as unknown as HTMLFormElement);
    } catch {
      data = new FormData(form as unknown as HTMLFormElement);
    }
    const end = begin();
    if (box && box.set) box.set({ pending: true, data, method: 'post', action: fn });
    let ok = false;
    Promise.resolve()
      .then(() => fn(data))
      .then(() => { ok = true; }, reportError)
      .then(() => {
        if (box && box.set) box.set(IDLE);
        end();
        if (ok && form.isConnected) (form as unknown as HTMLFormElement).reset();
      });
  }

  {
    const prev = options.vnode;
    options.vnode = (vnode: any) => {
      const p = vnode.props;
      const t = vnode.type;
      if (p && vnode.ref != null && typeof t === 'function' && !t._forwarded && !(t.prototype && t.prototype.render) && t !== c.Fragment) {
        // React 19: a function component receives ref as an ordinary prop.
        p.ref = vnode.ref;
        vnode.ref = null;
      }
      if (p && typeof vnode.type === 'string') {
        if (vnode.type === 'form' && isPlainAction(p.action)) {
          const box: FormBox = { fn: p.action };
          p.action = undefined;
          // Server render: the form posts to the action without JavaScript.
          const post = (box.fn as { $$krateFormURL?: unknown }).$$krateFormURL;
          if (typeof post === 'string' && typeof document === 'undefined') {
            p.action = post;
            if (p.method == null) p.method = 'post';
          }
          withRef(vnode, (el) => { el.__krateForm = box; });
          p.children = createElement(FormScope, { box }, p.children);
        } else if (isPlainAction(p.formAction)) {
          const fn = p.formAction as AnyFn;
          p.formAction = undefined;
          withRef(vnode, (el) => { el.__krateFormAction = fn; });
        }
      }
      if (prev) prev(vnode);
    };
    if (typeof document !== 'undefined') document.addEventListener('submit', onSubmit, false);
  }

  function useFormStatus(): FormStatus {
    return useContext(StatusCtx);
  }

  function requestFormReset(form: HTMLFormElement): void {
    form.reset();
  }

  // A dispatch wrapping a server action also names the endpoint a form posts to
  // without JavaScript, with the initial state as the leading argument (the
  // compat form hook renders it during a server render).
  function markNativePost(dispatch: any, action: any, initial: unknown, permalink: unknown): void {
    if (typeof action !== 'function' || typeof action.$$krateAction !== 'string' || typeof action.actionUrl !== 'string') return;
    if (Array.isArray(action.$$krateBound) && action.$$krateBound.length > 0) return;
    let first = 'null';
    try {
      first = JSON.stringify(initial === undefined ? null : initial) ?? 'null';
    } catch {
      first = 'null';
    }
    let target = action.actionUrl + '?__krate_args=' + encodeURIComponent('[' + first + ']');
    if (typeof permalink === 'string' && permalink.startsWith('/') && !permalink.startsWith('//')) {
      target += '&__krate_return=' + encodeURIComponent(permalink);
    }
    Object.defineProperty(dispatch, '$$krateFormURL', { value: target });
  }

  function useActionState<S>(
    action: (prev: S, payload: unknown) => S | Promise<S>,
    initialState: S,
    _permalink?: string,
  ): [S, (payload: unknown) => Promise<void>, boolean] {
    const [state, setState] = useState(initialState);
    const [pending, setPending] = useState(false);
    const [failure, setFailure] = useState(null as null | { error: unknown });
    const live = useRef(null as any);
    if (!live.current) live.current = { state, action, queued: 0, chain: Promise.resolve(), cancelled: false };
    const l = live.current;
    l.action = action;
    l.state = state;
    const dispatch = useCallback((payload: unknown): Promise<void> => {
      l.queued++;
      setPending(true);
      const end = begin();
      const run = l.chain.then(async () => {
        if (l.cancelled) return;
        const before = redirectCount();
        const next = await l.action(l.state, payload);
        // A redirecting action has no next state (Next throws there): the
        // page is being replaced, so the island keeps its state.
        if (redirectCount() !== before) return;
        l.state = next;
        setState(() => next);
      });
      l.chain = run.then(undefined, (error: unknown) => {
        // An error cancels the queued calls and surfaces at the nearest error boundary.
        l.cancelled = true;
        setFailure({ error });
      });
      return l.chain.then(() => {
        if (--l.queued === 0) {
          l.cancelled = false;
          setPending(false);
        }
        end();
      });
    }, []);
    if (failure) throw failure.error;
    if (!dispatch.$$krateFormURL) markNativePost(dispatch, action, initialState, _permalink);
    return [state, dispatch, pending];
  }

  function use(usable: any): any {
    if (isThenable(usable)) {
      const p = usable as PromiseLike<unknown> & { status?: string; value?: unknown; reason?: unknown };
      if (p.status === 'fulfilled') return p.value;
      if (p.status === 'rejected') throw p.reason;
      if (p.status !== 'pending') {
        p.status = 'pending';
        p.then(
          (v) => { p.status = 'fulfilled'; p.value = v; },
          (e) => { p.status = 'rejected'; p.reason = e; },
        );
      }
      // preact/compat's Suspense catches a thrown promise and re-renders when it settles.
      throw p;
    }
    // Preact's createContext returns a function carrying Provider and Consumer.
    if (usable && (typeof usable === 'object' || typeof usable === 'function') && 'Provider' in usable) return useContext(usable);
    throw new Error('use() received something that is neither a promise nor a context.');
  }

  function cache<F extends AnyFn>(fn: F): F {
    const root = new Map<unknown, any>();
    const result = Symbol('result');
    return function (this: unknown, ...args: unknown[]) {
      let node = root;
      for (const a of args) {
        let next = node.get(a);
        if (!next) node.set(a, (next = new Map()));
        node = next;
      }
      if (!node.has(result)) {
        try {
          node.set(result, { value: fn.apply(this, args) });
        } catch (error) {
          node.set(result, { error, failed: true });
        }
      }
      const r = node.get(result);
      if (r.failed) throw r.error;
      return r.value;
    } as unknown as F;
  }

  function useEffectEvent<F extends AnyFn>(fn: F): F {
    const ref = useRef(fn);
    ref.current = fn;
    return useCallback((...args: unknown[]) => ref.current(...args), []) as unknown as F;
  }

  // Preact's own takes no getServerSnapshot: a snapshot that reads `window`
  // failed the server render. As in React, the server and the render that
  // hydrates its markup (the island host sets options.__krateHydrating) use
  // the server snapshot, and a layout effect brings the browser's.
  function useSyncExternalStore<T>(subscribe: (fn: () => void) => () => void, getSnapshot: () => T, getServerSnapshot?: () => T): T {
    const first = useRef(true);
    const onServer = getServerSnapshot && first.current && (typeof document === 'undefined' || options.__krateHydrating);
    const value = onServer ? getServerSnapshot() : getSnapshot();
    const [{ store }, update] = useState(() => ({ store: { value, getSnapshot } }));
    const check = () => {
      let changed = true;
      try {
        const now = store.getSnapshot();
        changed = !Object.is(store.value, now);
        store.value = now;
      } catch {
        // The render that follows throws it, for an error boundary.
      }
      if (changed) update({ store });
    };
    useLayoutEffect(() => {
      first.current = false;
      store.value = value;
      store.getSnapshot = getSnapshot;
      check();
    }, [subscribe, value, getSnapshot]);
    useEffect(() => {
      check();
      return subscribe(check);
    }, [subscribe]);
    return value;
  }

  return {
    useOptimistic,
    useActionState,
    useFormState: useActionState,
    useFormStatus,
    requestFormReset,
    use,
    cache,
    useEffectEvent,
    startTransition,
    useTransition,
    useSyncExternalStore,
  };
}

// Events React treats as discrete: the effects of a render they cause are
// flushed at the end of its commit, not after paint.
const DISCRETE_EVENTS = [
  'beforeinput', 'blur', 'change', 'click', 'compositionend', 'compositionstart', 'contextmenu', 'copy', 'cut',
  'dblclick', 'dragend', 'dragstart', 'drop', 'focusin', 'focusout', 'input', 'keydown', 'keypress', 'keyup',
  'mousedown', 'mouseup', 'paste', 'pointercancel', 'pointerdown', 'pointerup', 'reset', 'submit',
  'touchcancel', 'touchend', 'touchstart',
];

/**
 * React 18 flushes the passive effects of a render caused by a discrete event
 * (a click, a key press, typing) synchronously at the end of its commit, and
 * renders the updates those effects make in the same task. Preact runs them
 * after the next frame, so a quick second event could render a component with
 * a new prop and a state update from its previous effects at once: react-colorful
 * then took its own color prop for user input and called onChange with a
 * stale colour. While a discrete event's task runs, this flushes Preact's
 * effect queue after every commit (Preact's render loop picks up the updates
 * they make); otherwise effects keep running after paint. The compiler's
 * client builds call it from their `react` module, once per Preact instance.
 */
export function installDiscreteEffects(options: any): void {
  if (typeof window === 'undefined' || typeof document === 'undefined' || options.__krateDiscrete) return;
  options.__krateDiscrete = true;
  let discrete = false;
  let clearing = false;
  let flushEffects: (() => void) | null = null;
  const onEvent = () => {
    discrete = true;
    if (clearing) return;
    clearing = true;
    setTimeout(() => {
      discrete = false;
      clearing = false;
    }, 0);
  };
  for (const type of DISCRETE_EVENTS) window.addEventListener(type, onEvent, true);

  // Preact's default afterNextFrame, used outside discrete events. The flush
  // function preact/hooks hands over is always the same one, so it is kept.
  const prevRaf = options.requestAnimationFrame;
  options.requestAnimationFrame = (cb: () => void) => {
    flushEffects = cb;
    if (prevRaf) return prevRaf(cb);
    let raf = 0;
    const done = () => {
      clearTimeout(timeout);
      if (typeof cancelAnimationFrame === 'function') cancelAnimationFrame(raf);
      setTimeout(cb);
    };
    const timeout = setTimeout(done, 100);
    if (typeof requestAnimationFrame === 'function') raf = requestAnimationFrame(done);
  };
  // options._commit (mangled __c) runs after refs and, through preact/hooks'
  // own wrapper, after layout effects. Only a commit that ends a render
  // flushes: a portal commits while its parent's render is still running, and
  // the queue then holds the effects of components rendered earlier in that
  // pass, whose layout and insertion effects have not run yet.
  const open = trackRenders(options);
  const prevCommit = options.__c;
  options.__c = (vnode: unknown, queue: unknown) => {
    if (prevCommit) prevCommit(vnode, queue);
    if (discrete && flushEffects && open.size === 0) flushEffects();
  };
}

/**
 * The vnodes whose diff has started and not finished, kept in
 * options.__krateOpen (the compiler's shared preact/hooks module installs the
 * same tracker). It is empty between renders. __b is Preact's diff hook; a
 * vnode whose render throws gets __e (the error hook) instead of diffed.
 */
export function trackRenders(options: any): Set<unknown> {
  if (options.__krateOpen) return options.__krateOpen;
  const open = new Set<unknown>();
  options.__krateOpen = open;
  const prevDiff = options.__b;
  const prevDiffed = options.diffed;
  const prevError = options.__e;
  options.__b = (vnode: unknown) => {
    open.add(vnode);
    if (prevDiff) prevDiff(vnode);
  };
  options.diffed = (vnode: unknown) => {
    open.delete(vnode);
    if (prevDiffed) prevDiffed(vnode);
  };
  options.__e = function (this: unknown, error: unknown, vnode: unknown, ...rest: unknown[]) {
    open.delete(vnode);
    return prevError.call(this, error, vnode, ...rest);
  };
  return open;
}
