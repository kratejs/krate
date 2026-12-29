import { display, prepare, rank, type Destination } from './shared';

type Maybe<T> = T | Promise<T>;
type Policy<C> = (context: C, signal: AbortSignal) => Maybe<boolean>;
export interface Route extends Destination {
  policy?: string;
  children?: Route[];
  search?: boolean;
}
export interface Provider<C> {
  permission: string;
  minLength?: number;
  limit?: number;
  filters?: string[];
  search(input: {
    context: C;
    query: string;
    filters: Record<string, string>;
    signal: AbortSignal;
    limit: number;
  }): Maybe<Destination[]>;
}
export function defineSearchSource<C>(source: Provider<C>) {
  return source;
}
export interface HandlerOptions<C> {
  context: (request: Request, signal: AbortSignal) => Maybe<C | null | undefined>;
  policies: Record<string, Policy<C>>;
  providers?: Record<string, Provider<C>>;
  routes?: Route[];
  timeout?: number;
  concurrency?: number;
}
function reply(status: number, results: Destination[] = [], failed = false) {
  return Response.json(
    { results, failed },
    { status, headers: { 'Cache-Control': 'private, no-store', Vary: 'Cookie, Authorization' } },
  );
}
async function body(request: Request, signal: AbortSignal) {
  const stream = request.body?.getReader();
  if (!stream) throw new Error('Invalid search payload');
  const cancel = () => void stream.cancel().catch(() => {});
  signal.addEventListener('abort', cancel, { once: true });
  try {
    const decoder = new TextDecoder();
    let bytes = 0,
      text = '';
    for (;;) {
      const { done, value } = await stream.read();
      if (done) break;
      bytes += value.length;
      if (bytes > 4096) {
        cancel();
        throw new Error('Invalid search payload');
      }
      text += decoder.decode(value, { stream: true });
    }
    signal.throwIfAborted();
    return JSON.parse(text + decoder.decode());
  } finally {
    signal.removeEventListener('abort', cancel);
    stream.releaseLock();
  }
}
const owns = (object: object, key: string) => Object.prototype.hasOwnProperty.call(object, key);

export function createSearchHandler<C>(options: HandlerOptions<C>) {
  const providers = options.providers || {};
  const routes: { row: Route; checks: string[] }[] = [];
  function collect(list: Route[], parents: string[]) {
    for (const row of list) {
      const checks = row.policy ? [...parents, row.policy] : parents;
      if (row.search !== false && checks.length) routes.push({ row, checks });
      collect(row.children || [], checks);
    }
  }
  collect(options.routes || [], []);
  let active = 0;
  return async function POST(request: Request): Promise<Response> {
    if (request.method !== 'POST') return reply(405);
    const site = request.headers.get('sec-fetch-site');
    if (
      request.headers.get('content-type')?.split(';')[0].trim() !== 'application/json' ||
      (site && site !== 'same-origin')
    )
      return reply(403);
    if (active >= Math.max(1, Math.min(options.concurrency ?? 8, 32))) return reply(429);
    const controller = new AbortController();
    const signal = controller.signal;
    const stop = () => controller.abort();
    request.signal.addEventListener('abort', stop, { once: true });
    const timeout = setTimeout(stop, Math.min(options.timeout ?? 3000, 10000));
    const cancelled = new Promise<Response>((resolve) =>
      signal.addEventListener('abort', () => resolve(reply(503, [], true)), { once: true }),
    );
    async function run() {
      let input;
      try {
        input = await body(request, signal);
      } catch {
        return reply(400);
      }
      if (
        !input ||
        typeof input !== 'object' ||
        Object.keys(input).some((k) => !['source', 'query', 'limit', 'filters'].includes(k))
      )
        return reply(400);
      const { source, query, limit = 8, filters = {} } = input;
      if (
        typeof source !== 'string' ||
        typeof query !== 'string' ||
        !query.trim() ||
        query.length > 160 ||
        !Number.isInteger(limit) ||
        limit < 1 ||
        limit > 30 ||
        !filters ||
        typeof filters !== 'object' ||
        Array.isArray(filters)
      )
        return reply(400);
      const provider = owns(providers, source) ? providers[source] : undefined;
      if (!provider && source !== 'routes') return reply(400);
      if (
        Object.entries(filters).some(
          ([k, v]) => !provider?.filters?.includes(k) || typeof v !== 'string' || v.length > 100,
        )
      )
        return reply(400);
      signal.throwIfAborted();
      const context = await options.context(request, signal);
      if (!context) return reply(200);
      const decisions = new Map<string, Promise<boolean>>();
      async function allowed(name: string) {
        signal.throwIfAborted();
        if (!name || !owns(options.policies, name)) return false;
        if (!decisions.has(name))
          decisions.set(name, Promise.resolve(options.policies[name](context as C, signal)));
        return (await decisions.get(name)) === true;
      }
      if (provider) {
        if (query.trim().length < (provider.minLength ?? 2) || !(await allowed(provider.permission)))
          return reply(200);
        signal.throwIfAborted();
        const count = Math.max(1, Math.min(provider.limit ?? limit, limit));
        const rows = await provider.search({ context, query: query.trim(), limit: count, signal, filters });
        return reply(200, rows.slice(0, count).flatMap(display));
      }
      const matches = [];
      const score = rank(query);
      for (const { row, checks } of routes) {
        let permitted = true;
        for (const name of checks)
          if (!(await allowed(name))) {
            permitted = false;
            break;
          }
        if (!permitted) continue;
        const weight = score(prepare(row));
        if (weight) matches.push({ row, weight });
      }
      return reply(
        200,
        matches
          .sort((a, b) => b.weight - a.weight)
          .slice(0, limit)
          .flatMap((m) => display(m.row)),
      );
    }
    try {
      if (request.signal.aborted) return reply(503, [], true);
      active++;
      // Keep the slot until a cancelled provider has actually stopped.
      const running = run()
        .catch(() => reply(503, [], true))
        .finally(() => {
          active--;
        });
      return await Promise.race([running, cancelled]);
    } finally {
      clearTimeout(timeout);
      request.signal.removeEventListener('abort', stop);
    }
  };
}
