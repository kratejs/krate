// Run from the repository root with pnpm exec tsx packages/search/benchmark.ts.
import { strict as assert } from 'node:assert';
import { gzipSync } from 'node:zlib';
import { createSearch } from './src/index';

const cases = [
  ['createSignal', 'createSignal'],
  ['use resource', 'useResource'],
  ['login', 'Authentication'],
  ['routign', 'Routing'],
  ['C++', 'C++'],
  ['foo_bar', 'fooBar'],
  ['setup', 'Installation'],
];
const docs = Array.from({ length: 1000 }, (_, i) => ({
  title: cases[i]?.[1] || 'Guide ' + i,
  path: '/docs/' + i + '/',
  content: 'Reference for component ' + i,
  keywords: i === 6 ? ['setup'] : [],
}));
const bytes = JSON.stringify(docs);
const factory = () =>
  createSearch({ public: { index: '/index.json', synonyms: { login: ['authentication'] } } });
const manual = () => {
  let index: typeof docs | undefined;
  return {
    query: async (q: string) => {
      index ??= await (await fetch('/index.json')).json();
      return index!
        .filter((r) => (r.title + ' ' + r.content).toLowerCase().includes(q.toLowerCase()))
        .slice(0, 8);
    },
  };
};
async function bench(create: typeof factory | typeof manual) {
  const warm = create();
  let relevant = 0;
  for (const [query, title] of cases) {
    const matches = await warm.query(query);
    if (matches.slice(0, 3).some((hit) => hit.title === title)) relevant++;
  }
  const measure = async (cold: boolean) => {
    const samples = [];
    for (let i = 0; i < 70; i++) {
      const client = cold ? create() : warm;
      const start = performance.now();
      await client.query(cases[i % cases.length][0]);
      samples.push(performance.now() - start);
    }
    samples.sort((a, b) => a - b);
    return [samples[34], samples[66]].map((v) => Number(v.toFixed(2)));
  };
  return { relevant, cold: await measure(true), warm: await measure(false) };
}
const original = globalThis.fetch;
try {
  globalThis.fetch = async () => new Response(bytes);
  const krate = await bench(factory);
  assert.equal(krate.relevant, cases.length);
  console.log({
    bytes: Buffer.byteLength(bytes),
    gzip: gzipSync(bytes).length,
    krate,
    manual: await bench(manual),
  });
} finally {
  globalThis.fetch = original;
}
