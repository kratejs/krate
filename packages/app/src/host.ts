// Host-side signals for TS host code (marked @host).
import type { HostSignal } from "./types.js";

export type { HostSignal, ReadonlyHostSignal } from "./types.js";

export function hostSignal<T>(initial: T): HostSignal<T> {
  let value = initial;
  let revision = 0;
  const subs = new Set<(v: T) => void>();
  const sig: HostSignal<T> = {
    get: () => value,
    set(v) {
      value = v;
      const current = ++revision;
      let failure: { error: unknown } | undefined;
      for (const fn of [...subs]) {
        // A nested set has already delivered the newer value.
        if (revision !== current) break;
        try {
          fn(v);
        } catch (error) {
          // Keep the synchronous error visible without starving the bridge.
          failure ??= { error };
        }
      }
      if (failure) throw failure.error;
    },
    update(f) {
      sig.set(f(value));
    },
    subscribe(fn) {
      subs.add(fn);
      return () => {
        subs.delete(fn);
      };
    },
  };
  // The compiler-generated host entry finds signals by this brand and
  // registers them under their export id (registerSignal(id, sig)).
  Object.defineProperty(sig, "__krateHostSignal", { value: true });
  return sig;
}
