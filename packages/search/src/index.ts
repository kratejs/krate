import { createSignal } from '@krate/runtime';
import { publicIndex, type PublicOptions, type QueryOptions } from './public';
import { local, display, prepare, rank, type Destination } from './shared';

export type { PublicOptions, QueryOptions, Destination };
export interface Command {
  id: string;
  title: string;
  keywords?: string[];
  run: () => void;
}
export type Hit = (({ kind: 'link' } & Destination) | { kind: 'command'; command: string; title: string }) & {
  id: string;
  source: string;
  /** UTF-16 ranges in the plain title. */
  highlights: [number, number][];
  breadcrumbs: string[];
};
export interface SearchOptions extends QueryOptions {
  public?: false | PublicOptions;
  private?: { endpoint: string; sources: string[] };
  commands?: () => Command[];
  debounce?: number;
  /** Group order by URL prefix. Scopes cannot enable another source. */
  scopes?: Record<string, string[]>;
  diagnostics?: (event: { source: string; elapsed: number; failed: boolean }) => void;
}
export interface Group {
  source: string;
  results: Hit[];
  pending: boolean;
  failed: boolean;
}
const eventName = 'krate:session-change';
export function invalidateSearch() {
  window.dispatchEvent(new Event(eventName));
}
function highlights(title: string, query: string): [number, number][] {
  const matches: [number, number][] = [];
  const words = query
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  if (words.length)
    for (const m of title.matchAll(new RegExp(words.join('|'), 'giu')))
      matches.push([m.index!, m.index! + m[0].length]);
  return matches;
}
function links(rows: Destination[], source: string, q: string): Hit[] {
  const seen = new Set();
  return rows
    .flatMap(display)
    .filter((row) => {
      if (seen.has(row.href)) return false;
      seen.add(row.href);
      return true;
    })
    .map((row) => ({
      ...row,
      kind: 'link',
      source,
      id: source + ':' + row.href,
      highlights: highlights(row.title, q),
      breadcrumbs: row.href.split(/[?#]/)[0].split('/').filter(Boolean).slice(0, -1),
    }));
}
function wait(ms: number, signal?: AbortSignal) {
  if (!ms) return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', cancel);
      resolve();
    }, ms);
    function cancel() {
      clearTimeout(timer);
      reject(signal?.reason);
    }
    signal?.addEventListener('abort', cancel, { once: true });
  });
}
export function createSearch(options: SearchOptions = {}) {
  const index = publicIndex(options.public || {});
  const remote = options.private;
  if (
    remote &&
    (!local(remote.endpoint) ||
      new Set(remote.sources).size !== remote.sources.length ||
      remote.sources.some((s) => !/^[-\w]+$/.test(s) || ['public', 'commands'].includes(s)))
  )
    throw new Error('Configure a same-origin search endpoint and unique private source names');
  const names = [
    ...(options.commands ? ['commands'] : []),
    ...(options.public === false ? [] : ['public']),
    ...(remote?.sources || []),
  ];
  const [groups, setGroups] = createSignal<Group[]>([]);
  const [text, setText] = createSignal('');
  const [selected, setSelected] = createSignal('');
  let generation = 0,
    controller: AbortController | undefined;
  function sources(opts: QueryOptions) {
    const allowed = options.sources ?? names;
    const list = [...new Set(opts.sources ?? allowed)].filter(
      (s) => names.includes(s) && allowed.includes(s),
    );
    if (!options.scopes || typeof location === 'undefined') return list;
    const scope = Object.keys(options.scopes)
      .filter(
        (p) =>
          p === '/' || location.pathname === p || location.pathname.startsWith(p.replace(/\/$/, '') + '/'),
      )
      .sort((a, b) => b.length - a.length)[0];
    const preferred = options.scopes[scope] || [];
    return [...new Set([...preferred.filter((s) => list.includes(s)), ...list])];
  }
  function commands(q: string, limit: number): Hit[] {
    const score = rank(q);
    return (options.commands?.() || [])
      .map((c) => ({ c, weight: q ? score(prepare({ ...c, href: '/' })) : 1 }))
      .filter((m) => m.weight)
      .sort((a, b) => b.weight - a.weight)
      .slice(0, limit)
      .map(({ c }) => ({
        kind: 'command',
        id: 'commands:' + c.id,
        command: c.id,
        title: c.title,
        highlights: highlights(c.title, q),
        breadcrumbs: [],
        source: 'commands',
      }));
  }
  async function load(source: string, q: string, opts: QueryOptions, debounce = 0): Promise<Group> {
    const started = performance.now();
    const limit = Math.max(1, Math.min(30, Math.floor(opts.limit ?? 8)));
    const signal = opts.signal;
    const group: Group = { source, results: [], pending: false, failed: false };
    try {
      signal?.throwIfAborted();
      if (source === 'commands') group.results = commands(q, limit);
      else if (q && source === 'public') group.results = links(await index.query(q, opts, limit), source, q);
      else if (q && remote) {
        await wait(debounce, signal);
        signal?.throwIfAborted();
        const response = await fetch(remote.endpoint, {
          method: 'POST',
          credentials: 'same-origin',
          cache: 'no-store',
          redirect: 'error',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ query: q, source, limit, filters: opts.filters }),
          signal,
        });
        if (!response.ok) throw new Error('Invalid search payload');
        const data = await response.json();
        if (data.failed || !Array.isArray(data.results)) throw new Error('Invalid search payload');
        group.results = links(data.results.slice(0, limit), source, q);
      }
      signal?.throwIfAborted();
    } catch {
      signal?.throwIfAborted();
      group.failed = true;
    }
    options.diagnostics?.({ source, elapsed: performance.now() - started, failed: group.failed });
    return group;
  }
  function intent(value: string, opts: QueryOptions) {
    const text = value.trim().slice(0, 160);
    const only = text.startsWith('>') ? 'commands' : /^in:([-\w]+)\s/.exec(text)?.[1];
    return {
      q: only ? text.slice(only === 'commands' && text.startsWith('>') ? 1 : only.length + 3).trim() : text,
      requested: sources(opts).filter((source) => !only || source === only),
    };
  }
  async function query(value: string, opts: QueryOptions = {}) {
    const { q, requested } = intent(value, opts);
    const batches = await Promise.all(requested.map((s) => load(s, q, { ...options, ...opts })));
    const hits = batches.flatMap((g) => g.results);
    if (batches.length && batches.every((g) => g.failed)) throw new Error('Search unavailable');
    return hits;
  }
  function results() {
    return groups().flatMap((g) => g.results);
  }
  function publish(next: Group[]) {
    setGroups(next);
    const hits = next.flatMap((g) => g.results);
    if (!hits.some((h) => h.id === selected())) setSelected(hits[0]?.id || '');
  }
  async function update(value: string, retry?: string, refresh = false) {
    const mine = ++generation;
    controller?.abort();
    controller = new AbortController();
    const signal = controller.signal;
    const { q, requested } = intent(value, options);
    setText(value);
    const previous = groups();
    const next = requested.map((source) => {
      const done = previous.find((g) => g.source === source && !g.pending);
      if (source === 'commands')
        return { source, results: commands(q, options.limit ?? 8), pending: false, failed: false };
      if (done && ((retry && source !== retry) || (refresh && source === 'public'))) return done;
      return { source, results: [], pending: !!q, failed: false };
    });
    publish(next);
    await Promise.all(
      next
        .filter((g) => g.pending)
        .map(async (g) => {
          try {
            const group = await load(g.source, q, { ...options, signal }, options.debounce ?? 120);
            if (mine === generation) publish(groups().map((old) => (old.source === g.source ? group : old)));
          } catch (error) {
            if (!signal.aborted) throw error;
          }
        }),
    );
  }
  function clear() {
    generation++;
    controller?.abort();
    setText('');
    publish([]);
  }
  function invalidate() {
    return update(text(), undefined, true);
  }
  function listen() {
    const refresh = () => {
      void invalidate();
    };
    const hide = () => {
      generation++;
      controller?.abort();
      publish(groups().filter((g) => g.source === 'public' && !g.pending));
    };
    let channel: BroadcastChannel | undefined;
    if (remote && typeof window.BroadcastChannel === 'function') {
      try {
        channel = new window.BroadcastChannel(eventName);
        channel.onmessage = refresh;
      } catch {
        /* Focus revalidates the session when channels are unavailable. */
      }
    }
    window.addEventListener(eventName, refresh);
    window.addEventListener('focus', refresh);
    window.addEventListener('pagehide', hide);
    window.addEventListener('pageshow', refresh);
    return () => {
      clear();
      channel?.close();
      window.removeEventListener(eventName, refresh);
      window.removeEventListener('focus', refresh);
      window.removeEventListener('pagehide', hide);
      window.removeEventListener('pageshow', refresh);
    };
  }
  function run(id: string) {
    const hit = results().find((h) => h.id === id);
    if (hit?.kind === 'command')
      options
        .commands?.()
        .find((c) => c.id === hit.command)
        ?.run();
  }
  return {
    query,
    preload: async () => {
      if (sources(options).includes('public')) await index.preload();
    },
    inspect: index.inspect,
    groups,
    text,
    results,
    selected,
    setSelected,
    update,
    clear,
    listen,
    invalidate,
    run,
    retry: (source: string) => update(text(), source),
  };
}
export const search = createSearch();
