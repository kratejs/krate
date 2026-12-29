import { local, display, prepare, rank, type Destination } from './shared';

export interface PublicOptions {
  index?: string;
  engine?: 'pagefind' | 'json';
  pagefind?: string;
  synonyms?: Record<string, string[]>;
  ranking?: { termFrequency?: number; pageLength?: number; termSimilarity?: number; termSaturation?: number };
  excerptLength?: number;
}
export interface QueryOptions {
  sources?: string[];
  filters?: Record<string, string>;
  limit?: number;
  signal?: AbortSignal;
  sort?: Record<string, 'asc' | 'desc'>;
}
interface RecordRow {
  path: string;
  title: string;
  section?: string;
  content: string;
  keywords?: string[];
  filters?: Record<string, string[]>;
}
interface Fragment {
  url: string;
  plain_excerpt?: string;
  excerpt?: string;
  title?: string;
  meta?: { title?: string };
  sub_results?: Fragment[];
}
interface Pagefind {
  options(options: object): Promise<void>;
  init(): Promise<void>;
  search(text: string, options: object): Promise<{ results: { data(): Promise<Fragment> }[] }>;
}
function plain(value = '') {
  return value
    .replace(/<\/?mark>/g, '')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#0?39;|&apos;/g, "'")
    .replace(/&nbsp;/g, ' ')
    .replace(/&amp;/g, '&');
}
function required(path: string) {
  if (!local(path)) throw new Error('Use a same-origin search asset path');
  return path;
}
function compile(rows: RecordRow[]) {
  return rows
    .filter((r) => local(r.path))
    .map((row) => ({ row, entry: prepare({ ...row, href: row.path }, row.content) }));
}
export function publicIndex(options: PublicOptions = {}) {
  let records: Promise<ReturnType<typeof compile>> | undefined;
  let module: Promise<Pagefind> | undefined;
  let bytes = 0,
    count = 0;
  function settings() {
    const meta =
      typeof document === 'undefined'
        ? null
        : document.querySelector<HTMLMetaElement>('meta[name="krate-search"]');
    const index = required(options.index || meta?.content || '/docs/data/search-index.json');
    const base = index.replace(/\/docs\/data\/search-index\.json$/, '');
    const path = required(options.pagefind || (base === index ? '' : base) + '/pagefind/');
    return {
      index,
      path,
      engine: options.engine || (options.index ? 'json' : meta?.dataset.engine || 'json'),
    };
  }
  function json() {
    return (records ??= fetch(settings().index, { redirect: 'error' })
      .then(async (response) => {
        if (!response.ok) throw new Error('Search index unavailable');
        const data = await response.arrayBuffer();
        const rows = compile(JSON.parse(new TextDecoder().decode(data)));
        bytes = data.byteLength;
        count = rows.length;
        return rows;
      })
      .catch((error) => {
        records = undefined;
        throw error;
      }));
  }
  function pagefind() {
    const path = settings().path;
    return (module ??= import(path + 'pagefind.js')
      .then(async (pf: Pagefind) => {
        await pf.options({
          basePath: path,
          baseUrl: path.replace(/pagefind\/$/, ''),
          ranking: options.ranking,
          excerptLength: options.excerptLength ?? 30,
        });
        await pf.init();
        return pf;
      })
      .catch((error) => {
        module = undefined;
        throw error;
      }));
  }
  async function preload() {
    if (settings().engine === 'pagefind' && !options.synonyms) {
      try {
        await pagefind();
        return;
      } catch {
        /* JSON fallback */
      }
    }
    await json();
  }
  async function query(text: string, opts: QueryOptions, limit: number) {
    const { filters = {}, sort, signal } = opts;
    signal?.throwIfAborted();
    if (settings().engine === 'pagefind' && !options.synonyms) {
      try {
        const pf = await pagefind();
        signal?.throwIfAborted();
        const { results } = await pf.search(text, { filters, sort });
        const hits: Destination[] = [];
        const seen = new Set<string>();
        for (let i = 0; i < results.length && hits.length < limit; i += limit) {
          signal?.throwIfAborted();
          const docs = await Promise.all(results.slice(i, i + limit).map((r) => r.data()));
          for (const doc of docs) {
            const title = plain(doc.meta?.title || doc.title || 'Untitled');
            for (const match of doc.sub_results?.length ? doc.sub_results : [doc]) {
              if (seen.has(match.url)) continue;
              seen.add(match.url);
              hits.push(
                ...display({
                  href: match.url,
                  title,
                  section: match.url.includes('#') ? plain(match.title) : undefined,
                  excerpt: plain(match.plain_excerpt || match.excerpt),
                }),
              );
            }
          }
        }
        return hits.slice(0, limit);
      } catch (error) {
        signal?.throwIfAborted();
        if (sort || options.ranking) throw error;
      }
    }
    if (sort || options.ranking) throw new Error('This search requires Pagefind');
    const rows = await json();
    signal?.throwIfAborted();
    const score = rank(text, options.synonyms);
    const keys = Object.entries(filters);
    const language = typeof document === 'undefined' ? '' : document.documentElement.lang;
    if (!filters.language && language && rows.some((r) => r.row.filters?.language?.includes(language)))
      keys.push(['language', language]);
    const matches = [];
    for (const { row, entry } of rows) {
      if (!keys.every(([k, v]) => row.filters?.[k]?.includes(v))) continue;
      const weight = score(entry);
      if (weight) matches.push({ row, weight });
    }
    return matches
      .sort((a, b) => b.weight - a.weight)
      .slice(0, limit)
      .flatMap(({ row }) => {
        const start = Math.max(0, row.content.toLowerCase().indexOf(text.toLowerCase()) - 50);
        return display({
          href: row.path,
          title: row.title,
          section: row.section,
          excerpt: row.content.slice(start, start + (options.excerptLength ?? 30) * 6),
        });
      });
  }
  return { query, preload, inspect: () => ({ ...settings(), bytes, records: count }) };
}
