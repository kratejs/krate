/**
 * The `react` module of a server bundle (an SSR page or server component).
 *
 * The compiler maps `import { ... } from "react"` in a server bundle onto this
 * module. It exports the part of React's API that has a meaning while a server
 * renders: effects are no-ops (React's server renderer never runs them),
 * `cache` memoizes per request, and the transition/optimistic/action hooks
 * return their initial state. Names that would behave differently from React
 * here (createContext, ...) are not exported, so importing
 * them fails the build instead of silently misbehaving. State hooks return
 * their initial state as React's server renderer does.
 */
import { Suspense, Fragment, jsx, lazy, createSignal, createEffect, createMemo, onCleanup, onMount } from './server.js';
import { currentRenderScope, type CacheScope } from './cache-scope.js';

export { Suspense, Fragment, lazy, createSignal, createEffect, createMemo, onCleanup, onMount };

type AnyFn = (...args: any[]) => any;

/** Effects never run while a server renders. */
export function useEffect(_effect: () => unknown, _deps?: readonly unknown[] | null): void {}
export function useLayoutEffect(_effect: () => unknown, _deps?: readonly unknown[] | null): void {}
export function useInsertionEffect(_effect: () => unknown, _deps?: readonly unknown[] | null): void {}

export function createElement(type: any, props?: Record<string, any> | null, ...children: unknown[]): unknown {
  const p: Record<string, any> = { ...props };
  delete p.key;
  delete p.ref;
  if (children.length === 1) p.children = children[0];
  else if (children.length > 1) p.children = children;
  return jsx(type, p);
}

export function forwardRef<P = any>(render: (props: P, ref: unknown) => unknown): (props: P) => unknown {
  return (props: P) => render(props, null);
}

export function memo<C>(component: C, _compare?: unknown): C {
  return component;
}

export function startTransition(fn: () => unknown): void {
  fn();
}

export function useTransition(): [boolean, (fn: () => unknown) => void] {
  return [false, startTransition];
}

export function useOptimistic<T>(passthrough: T, _reducer?: unknown): [T, (action: unknown) => void] {
  return [passthrough, () => {}];
}

/**
 * Until the page hydrates, the form posts to a server action itself. The
 * initial state goes with it in the open, as prerendered pages write it, after
 * what an inline action captured: the action treats it as client input.
 */
export function useActionState<S>(action: unknown, initialState: S, permalink?: string): [S, () => void, boolean] {
  const dispatch = () => {};
  const target = nativeTarget(action, initialState, permalink);
  if (target) Object.defineProperty(dispatch, 'actionUrl', { value: target });
  return [initialState, dispatch, false];
}

function nativeTarget(action: unknown, initial: unknown, permalink: unknown): string {
  if (typeof action !== 'function') return '';
  const { actionUrl, $$krateBound: bound } = action as { actionUrl?: unknown; $$krateBound?: unknown };
  if (typeof actionUrl !== 'string') return '';
  const [path, query = ''] = actionUrl.split('?');
  const captured = new URLSearchParams(query).get('__krate_args');
  if (!captured && Array.isArray(bound) && bound.length > 0) return '';
  const args = JSON.stringify([...(captured ? JSON.parse(captured) : []), initial ?? null]);
  const target = path + '?__krate_args=' + encodeURIComponent(args);
  const back = typeof permalink === 'string' && permalink.startsWith('/') && !permalink.startsWith('//');
  return back ? target + '&__krate_return=' + encodeURIComponent(permalink) : target;
}

/**
 * State hooks as React's server renderer runs them: the initial state, and
 * setters that do nothing (no update commits while a server renders).
 */
export function useState<S>(initial: S | (() => S)): [S, (next: S | ((prev: S) => S)) => void] {
  return [typeof initial === 'function' ? (initial as () => S)() : initial, () => {}];
}

export function useReducer<S, A, I = S>(_reducer: (s: S, a: A) => S, arg: I, init?: (arg: I) => S): [S, (action: A) => void] {
  return [init ? init(arg) : (arg as unknown as S), () => {}];
}

export function useRef<T>(initial: T): { current: T } {
  return { current: initial };
}

export function useMemo<T>(factory: () => T, _deps?: readonly unknown[] | null): T {
  return factory();
}

export function useCallback<F>(fn: F, _deps?: readonly unknown[] | null): F {
  return fn;
}

/** React renders the initial value on the server when one is given. */
export function useDeferredValue<T>(value: T, initialValue?: T): T {
  return arguments.length > 1 ? (initialValue as T) : value;
}

/** React reads getServerSnapshot on the server and fails without one. */
export function useSyncExternalStore<T>(_subscribe: unknown, _getSnapshot: () => T, getServerSnapshot?: () => T): T {
  if (typeof getServerSnapshot !== 'function') {
    throw new Error('Missing getServerSnapshot, which is required for server-rendered content. Pass it as the third argument of useSyncExternalStore.');
  }
  return getServerSnapshot();
}

export function useImperativeHandle(_ref: unknown, _create: () => unknown, _deps?: readonly unknown[] | null): void {}
export function useDebugValue(_value: unknown): void {}

let idCounter = 0;

/** Ids are unique within the process; server-rendered output is never hydrated by React. */
export function useId(): string {
  return ':R' + (idCounter++).toString(36) + ':';
}

/**
 * use(promise) suspends as in React: a pending promise is thrown, and the
 * async server renderer renders the component again once it settled (its
 * status is recorded on the promise, React's bookkeeping).
 */
export function use<T>(usable: PromiseLike<T> | { _currentValue?: T; defaultValue?: T }): T {
  const u = usable as any;
  if (u && typeof u.then === 'function') {
    if (u.status === 'fulfilled') return u.value as T;
    if (u.status === 'rejected') throw u.reason;
    if (u.status !== 'pending') {
      u.status = 'pending';
      u.then(
        (v: T) => { u.status = 'fulfilled'; u.value = v; },
        (e: unknown) => { u.status = 'rejected'; u.reason = e; },
      );
    }
    throw u;
  }
  if (u && ('_currentValue' in u || 'defaultValue' in u)) return (u._currentValue ?? u.defaultValue) as T;
  throw new Error('use() received something that is neither a promise nor a context.');
}

interface CallNode {
  done: boolean;
  value?: unknown;
  error?: unknown;
  failed?: boolean;
  next?: Map<unknown, CallNode>;
}

const perRequest = new WeakMap<CacheScope, WeakMap<AnyFn, CallNode>>();

/**
 * React's cache(): memoizes fn by argument identity for the request being
 * rendered. Results and thrown errors are both remembered, so a promise
 * returned by fn is shared by every caller in the request. Outside a render
 * (an API route, module scope) there is no request to scope the memo to, so
 * fn runs on every call, as in React.
 */
export function cache<F extends AnyFn>(fn: F): F {
  const wrapped: AnyFn = function (this: unknown, ...args: unknown[]) {
    const scope = currentRenderScope();
    if (!scope) return fn.apply(this, args);
    let byFn = perRequest.get(scope);
    if (!byFn) {
      byFn = new WeakMap();
      perRequest.set(scope, byFn);
    }
    let node = byFn.get(wrapped);
    if (!node) {
      node = { done: false };
      byFn.set(wrapped, node);
    }
    for (const arg of args) {
      if (!node.next) node.next = new Map();
      let child = node.next.get(arg);
      if (!child) {
        child = { done: false };
        node.next.set(arg, child);
      }
      node = child;
    }
    if (node.done) {
      if (node.failed) throw node.error;
      return node.value;
    }
    try {
      node.value = fn.apply(this, args);
    } catch (e) {
      node.failed = true;
      node.error = e;
      node.done = true;
      throw e;
    }
    node.done = true;
    return node.value;
  };
  return wrapped as unknown as F;
}

/** The base of class components: the server renders them once, from their first state. */
export class Component {
  props: Record<string, unknown>;
  state: Record<string, unknown> = {};
  context: unknown = undefined;
  refs: Record<string, unknown> = {};
  constructor(props?: Record<string, unknown>) {
    this.props = props ?? {};
  }
  setState(_update: unknown, _callback?: () => void): void {}
  forceUpdate(_callback?: () => void): void {}
  render(): unknown {
    return null;
  }
}

export class PureComponent extends Component {}

export default {
  Component, PureComponent, Suspense, Fragment, lazy, createElement, forwardRef, memo, cache, use, useId, startTransition, useTransition,
  useOptimistic, useActionState, useEffect, useLayoutEffect, useInsertionEffect, useState, useReducer, useRef,
  useMemo, useCallback, useDeferredValue, useSyncExternalStore, useImperativeHandle, useDebugValue,
};
