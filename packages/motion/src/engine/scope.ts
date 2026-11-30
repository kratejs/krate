// Scopes: what AnimatePresence, MotionConfig, LayoutGroup and LazyMotion give
// the motion elements under them. A scope is created once per provider
// instance (compiled code creates it at the top of the component that writes
// the provider, so elements in the same JSX get it directly; elements in
// other components get it through the provider's context).

export type ScopeKind = 'presence' | 'config' | 'group' | 'lazy';

export interface Scope {
  kind: ScopeKind;
  /** The provider's current props. */
  get: () => Record<string, any>;
  parent: Scope | null;
  /** Mount batch the scope was created in (AnimatePresence `initial={false}`). */
  batch: number;
  /** Per-scope state (presence bookkeeping, layout group registry). */
  state: Record<string, any>;
}

/** Counts mount batches; batch 0 is the page's hydration. */
export const batches = { current: 0, hydrated: false };

/**
 * Normalizes what a context read gives (a scope, a `{ s }` context value, or
 * a getter of either, as compiled hydration code passes it) to a scope.
 */
export function resolveScope(v: unknown): Scope | null {
  for (let i = 0; i < 3 && typeof v === 'function'; i++) v = (v as () => unknown)();
  if (!v || typeof v !== 'object') return null;
  if ((v as { kind?: unknown }).kind && typeof (v as Scope).get === 'function') return v as Scope;
  const s = (v as { s?: unknown }).s;
  return s ? resolveScope(s) : null;
}

/** Creates the scope of a provider (`kind`, live props `get`) under `parent`. */
export function createScope(kind: ScopeKind, get: () => Record<string, any>, parent?: unknown): Scope {
  let resolvedParent: Scope | null | undefined;
  const scope: Scope = {
    kind,
    get,
    get parent() {
      if (resolvedParent === undefined) resolvedParent = resolveScope(parent);
      return resolvedParent;
    },
    batch: batches.current,
    state: {},
  } as Scope;
  return scope;
}

/** The nearest scope of `kind` at or above `scope`. */
export function findScope(scope: Scope | null, kind: ScopeKind): Scope | null {
  for (let s = scope; s; s = s.parent) if (s.kind === kind) return s;
  return null;
}

/** MotionConfig values merged from every MotionConfig above. */
export function configFromScope(scope: Scope | null): Record<string, any> {
  const chain: Scope[] = [];
  for (let s = scope; s; s = s.parent) if (s.kind === 'config') chain.unshift(s);
  const out: Record<string, any> = {};
  for (const s of chain) {
    const p = s.get() || {};
    for (const key of ['transition', 'reducedMotion', 'transformPagePoint', 'isStatic', 'nonce']) {
      if (p[key] === undefined) continue;
      if (key === 'transition' && out.transition && p.transition && p.transition.inherit) out.transition = { ...out.transition, ...p.transition };
      else out[key] = p[key];
    }
  }
  return out;
}

/** The LayoutGroup id prefix for layoutId (nested groups join with "-"). */
export function layoutGroupId(scope: Scope | null): string | undefined {
  const ids: string[] = [];
  for (let s = scope; s; s = s.parent) {
    if (s.kind !== 'group') continue;
    const { id, inherit = true } = s.get() || {};
    if (id) ids.unshift(id);
    if (inherit === false || inherit === 'id') break;
  }
  return ids.length ? ids.join('-') : undefined;
}
