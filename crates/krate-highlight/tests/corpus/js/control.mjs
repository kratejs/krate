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
