import { createSignal, own } from 'krate:compact';
import { readDurableState, readPersisted, resolvePersist, subscribePersist, writePersisted } from 'krate:dist/storage.js';

/** createSignal where one may be kept in the browser's storage. */
export function persisted(value, options) {
  if (!options || !options.persist) return createSignal(value, options);
  const p = resolvePersist(options.persist);
  const durable = readDurableState(p.key, p.deserialize);
  const found = durable.found ? durable : readPersisted(p);
  const [get, set] = createSignal(found.found ? found.value : value, { react: options.react });
  if (p.sync) {
    own(subscribePersist(p, (raw) => {
      if (raw === null) return;
      try {
        const v = p.deserialize(raw);
        set(() => v);
      } catch {
        // Another version of the page wrote it.
      }
    }));
  }
  return [get, (next) => set((prev) => {
    const v = typeof next === 'function' ? next(prev) : next;
    if (!Object.is(v, prev)) writePersisted(p, v);
    return v;
  })];
}
