// Standalone, no npm dependencies. Run with Node 22+ and a local Krate CLI.
// node scripts/collection-control.mjs <krate-binary> [new-report.json]
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync,
  renameSync, rmSync, statSync, utimesSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { stripVTControlCharacters } from 'node:util';

const [binary, report] = process.argv.slice(2);
if (!binary) throw new Error('Supply a local Krate CLI binary.');
const cli = resolve(binary);
const sha = x => createHash('sha256').update(x).digest('hex');
const result = { node: process.version, cli: sha(readFileSync(cli)), stages: [], passed: false };
const root = realpathSync(mkdtempSync(join(tmpdir(), 'krate-collection-')));
const site = join(root, 'site');
const file = p => join(site, p);
const read = p => readFileSync(file(p), 'utf8');
const write = (p, source) => {
  mkdirSync(dirname(file(p)), { recursive: true });
  writeFileSync(file(p), source);
};
const generated = ['.krate', 'dist', 'src/krate-content.d.ts', 'src/krate-env.d.ts'];
const history = 'dist/.krate/changes.json';
const fixedTime = 1700000000;
const baseUrl = 'https://proof.example';
const contentDir = 'src/content/blog';
const config = {
  output: 'static', outDir: 'dist', pagesDir: 'src/pages', publicDir: 'public',
  content: {
    blog: { dir: contentDir, schema: { title: { type: 'string', required: true }, date: 'date', description: 'string', updated: 'date' } },
    promos: { dir: 'src/content/promos', schema: { title: 'string' } },
  },
  plugins: [
    { name: 'docs', options: { contentDir, title: 'Proof', lastUpdated: false, theme: { name: 'proof', module: './src/theme.tsx' }, search: { enabled: true, engine: 'json' } } },
    { name: 'feed', options: { baseUrl, type: 'all', contentDir } },
    { name: 'sitemap', options: { baseUrl } },
  ],
};
const page = (slug, source) => write('src/pages/'+slug+'.tsx', 'import {getCollection} from "krate/content";\n'+source);
const detail = 'export function generateStaticParams(){return getCollection("blog").map(p=>({slug:p.slug}))}\n';
// A layout can use the compile-time helper without importing it. Check both
// forms, including the change in which entry the layout observes.
const layout = (featured, implicit = false) => {
  const source = `
export default function Layout(props:any){
  const post=getCollection("blog").find(p=>p.slug==="${featured}");
  return <main><aside dangerouslySetInnerHTML={{__html:post.html}} />{props.children}</main>
}`;
  if (implicit) write('src/pages/nested/_layout.tsx', source);
  else page('nested/_layout', source);
};
const blog = slug => contentDir+'/'+slug+'.md';
const entries = {
  alpha: { title: 'Oak', date: '2026-01-01', token: 'token-alpha' },
  beta: { title: 'Birch', date: '2026-01-02', token: 'token-beta' },
  gamma: { title: 'Elm', date: '2026-01-03', token: 'token-gamma' },
};
let promo = 'pine';
let featured = 'alpha';
const post = slug => {
  const { title, date, token } = entries[slug];
  write(blog(slug), `---
title: "${title}"
updated: 2026-02-11
date: ${date}
description: "Summary for ${title}"
---

Body **${token}**
`);
};
const banner = () => write('src/content/promos/intro.md', '---\ntitle: Banner\n---\n\nPromo **'+promo+'**\n');
function setup() {
  write('krate.config.ts', 'export default '+JSON.stringify(config));
  write('src/theme.tsx', 'export default function Theme(props:any){return <main><h1>{props.pageTitle}</h1>{props.children}</main>}');
  write('src/pages/nested/index.tsx', 'export default function Inner(){return <article>Nested page</article>}');
  write('src/pages/static.tsx', 'export default function Static(){return <main>Static page</main>}');
  layout(featured);
  page('index', `export default function Index(){
    return <main>{getCollection("blog").map(p=><article><h3>{p.data.title}</h3><div dangerouslySetInnerHTML={{__html:p.html}} /></article>)}</main>
  }`);
  page('blog/index', `export default function List(){
    const posts=getCollection("blog").sort((a,b)=>a.data.date<b.data.date?1:-1);
    return <main>{posts.map(p=><article><a href={\`/blog/\${p.slug}/\`}>{p.data.title}</a></article>)}</main>
  }`);
  page('blog/[slug]', detail+`export default function Detail(props:{params:{slug:string}}){
    const entry=getCollection("blog").find(p=>p.slug===props.params?.slug);
    return <main><h1>{entry.data.title}</h1><article dangerouslySetInnerHTML={{__html:entry.html}}/></main>
  }`);
  page('cross/[slug]', detail+`export default function Combined(props:{params:{slug:string}}){
    const post=getCollection("blog").find(p=>p.slug===props.params.slug);
    const selected=getCollection("blog").find(p=>p.slug==="alpha");
    return <main><h1>{post.data.title}</h1><aside dangerouslySetInnerHTML={{__html:selected.html}} /></main>
  }`);
  page('raw', 'export default function Raw(){const first=getCollection("blog")[0];return <main><pre>{first.body}</pre></main>}');
  page('selected', 'export default function Selected(){const post=getCollection("blog").find(p=>p.slug==="alpha");return <main><div dangerouslySetInnerHTML={{__html:post.html}} /></main>}');
  page('promo', 'export default function Promo(){const offer=getCollection("promos")[0];return <main><div dangerouslySetInnerHTML={{__html:offer.html}} /></main>}');
  for (const slug of Object.keys(entries)) post(slug);
  utimesSync(file(blog('alpha')), fixedTime, fixedTime);
  banner();
}
function files(paths) {
  const map = {};
  function visit(p) {
    const stat = statSync(file(p));
    if (stat.isFile()) map[p] = sha(readFileSync(file(p)));
    else {
      assert.ok(stat.isDirectory());
      for (const name of readdirSync(file(p)).sort()) visit(p+'/'+name);
    }
  }
  for (const p of paths) visit(p);
  return map;
}
function authored() {
  const map = files(['krate.config.ts','src']);
  for (const p of generated) delete map[p];
  return sha(JSON.stringify(map));
}
const html = slug => read('dist/'+(slug ? slug+'/' : '')+'index.html');
const includes = (s, text) => assert.ok(s.includes(text), 'Missing '+text+' in '+s.slice(-500));
function semantics() {
  const home = html('');
  const listing = html('blog');
  const sitemap = read('dist/sitemap.xml');
  const search = JSON.parse(read('dist/docs/data/search-index.json'));
  const feed = JSON.parse(read('dist/feed.json')).items;
  const manifest = JSON.parse(read('dist/.krate/manifest.json'));
  assert.deepEqual(manifest.staticOnlyRoutes, ['/blog/[slug]','/cross/[slug]']);
  const slugs = Object.keys(entries);
  const ordered = slugs.slice().sort((a,b) => entries[b].date.localeCompare(entries[a].date));
  assert.equal(search.length, slugs.length);
  assert.deepEqual(feed.map(p => p.url), ordered.map(s => baseUrl+'/docs/'+s+'/'));
  assert.deepEqual([...listing.matchAll(/href="\/blog\/([^/]+)\/"/g)].map(m => m[1]), ordered);
  for (const s of slugs) {
    const { title, date, token } = entries[s];
    includes(home, token);
    includes(home, title);
    includes(html('blog/'+s), title);
    includes(html('blog/'+s), token);
    includes(html('cross/'+s), title);
    includes(html('cross/'+s), entries.alpha.token);
    includes(html('docs/'+s), token);
    includes(listing, title);
    assert.ok(!listing.includes(token));
    const hit = search.find(e => e.path === '/docs/'+s+'/');
    assert.equal(hit.title, title);
    includes(hit.content, token);
    const item = feed.find(e => e.url === baseUrl+'/docs/'+s+'/');
    assert.equal(item.title, title);
    assert.equal(item.summary, 'Summary for '+title);
    assert.equal(item.date_published, date+'T00:00:00Z');
    for (const f of ['feed.xml','atom.xml']) {
      includes(read('dist/'+f), baseUrl+'/docs/'+s+'/');
      includes(read('dist/'+f), 'Summary for '+title);
    }
    for (const area of ['docs','blog','cross']) includes(sitemap, baseUrl+'/'+area+'/'+s+'/');
  }
  includes(html('raw'), '**'+entries[slugs.sort()[0]].token+'**');
  includes(html('selected'), entries.alpha.token);
  includes(html('nested'), entries[featured].token);
  includes(html('promo'), promo);
  includes(html('static'), 'Static page');
}
function build(stage) {
  const source = authored();
  const p = spawnSync(cli, ['build','--profile','--no-summary'], {
    cwd: site, encoding: 'utf8', timeout: 30000,
    env: { ...process.env, NO_COLOR: '1', SOURCE_DATE_EPOCH: '1700000000', KRATE_NO_BUILD_CACHE: '' },
  });
  if (p.error) throw p.error;
  const log = stripVTControlCharacters(p.stdout+'\n'+p.stderr);
  assert.equal(p.status, 0, stage+'\n'+log.slice(-2400));
  assert.equal(authored(), source, stage+' changed source inputs');
  const cache = log.match(/^ {2}build cache: (\d+) hit \/ (\d+) miss/m);
  assert.ok(cache, stage+' missing page-cache telemetry');
  semantics();
  const artifacts = files(generated.slice(1));
  const journal = JSON.parse(read(history));
  delete artifacts[history];
  return { source, artifacts, journal, hits: +cache[1], misses: +cache[2] };
}
const diff = (a,b) => [...new Set([...Object.keys(a), ...Object.keys(b)])].filter(p => a[p] !== b[p]).sort();
let previous = {};
function compare(stage) {
  const warm = build(stage);
  const change = diff(previous, warm.artifacts);
  if (stage === 'unchanged' || stage === 'final no-op') {
    assert.deepEqual(change, []);
    assert.ok(warm.hits > 0, 'No pages reused in no-op control');
    assert.equal(warm.journal.startupChanged, false);
    assert.equal(warm.journal.restartRequired, false);
  }
  if (stage.includes('body')) {
    assert.ok(!change.includes('dist/blog/index.html'), 'Listing changed on a body edit');
    // At least the two untouched details, the metadata list and the static page.
    assert.ok(warm.hits >= 4, stage+' discarded unaffected pages');
  }
  const journalled = [...warm.journal.added,...warm.journal.removed,...warm.journal.changed].sort();
  assert.deepEqual(journalled, change.filter(p => p.startsWith('dist/')), stage+' inaccurate output journal');
  // Keep the same absolute site path. Move all generated state out before
  // the independent build, then resume the exact prior incremental history.
  for (const [i,p] of generated.entries()) renameSync(file(p), join(root,'warm-'+i));
  const fresh = build(stage+' clean');
  assert.equal(warm.source, fresh.source);
  assert.equal(fresh.hits, 0, 'Clean replay reused existing cache');
  assert.deepEqual(diff(warm.artifacts, fresh.artifacts), [], stage+' differs from clean');
  for (const [i,p] of generated.entries()) {
    rmSync(file(p), {recursive:true, force:true});
    renameSync(join(root,'warm-'+i), file(p));
  }
  previous = warm.artifacts;
  const row = {
    stage, hits: warm.hits, misses: warm.misses, files: Object.keys(previous).length,
    changed: change.length, changedHtml: change.filter(p => p.endsWith('.html')),
    inputs: warm.source, output: sha(JSON.stringify(previous)),
  };
  result.stages.push(row);
  console.log(stage, row.hits+' hit / '+row.misses+' miss', row.files+' artifacts match');
}
try {
  setup();
  compare('initial');
  compare('unchanged');
  const first = statSync(file(blog('alpha')));
  entries.alpha.token = 'retry-alpha';
  post('alpha');
  assert.equal(statSync(file(blog('alpha'))).size, first.size);
  utimesSync(file(blog('alpha')), fixedTime, fixedTime);
  assert.equal(statSync(file(blog('alpha'))).mtimeMs, first.mtimeMs);
  compare('featured body');
  entries.beta.token = 'retry-beta';
  post('beta');
  compare('other body');
  entries.beta.title = 'Hazel';
  post('beta');
  compare('metadata');
  entries.beta.date = '2026-01-09';
  post('beta');
  compare('sort');
  renameSync(file(blog('gamma')), file(blog('delta')));
  entries.delta = entries.gamma;
  delete entries.gamma;
  compare('rename');
  entries.aardvark = { title: 'Alder', date: '2026-01-04', token: 'extra-token' };
  post('aardvark');
  compare('new first entry');
  rmSync(file(blog('aardvark')));
  delete entries.aardvark;
  compare('delete first entry');
  promo = 'fern';
  banner();
  compare('second collection');
  featured = 'beta';
  layout(featured, true);
  compare('layout edit');
  entries.beta.token = 'fresh-beta';
  post('beta');
  compare('layout body');
  compare('final no-op');
  result.passed = true;
} catch (error) {
  result.error = String(error);
  throw error;
} finally {
  rmSync(root,{recursive:true,force:true});
  if (report) writeFileSync(report, JSON.stringify(result,null,2)+'\n', {flag:'wx'});
}
