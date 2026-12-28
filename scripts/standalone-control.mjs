// Compare two local CLI binaries without a desktop app or external services.
// node scripts/standalone-control.mjs <reference> <candidate> [report.json] [--semantic]
//
// By default the emitted files must be byte-identical. With --semantic the
// candidate may emit other bytes and hashed names (a different compiler)
// but must keep the meaning and must not grow; see semantic-compare.mjs.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdtempSync, realpathSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { stripVTControlCharacters } from 'node:util';
import { tmpdir } from 'node:os';
import { join, dirname, resolve } from 'node:path';
import { compareStage, readTree } from './semantic-compare.mjs';

const argv = process.argv.slice(2);
const semantic = argv.includes('--semantic');
const [before, after, report] = argv.filter(a => a !== '--semantic');
if (!before || !after) throw new Error('Supply a reference binary and a candidate binary.');
const root = realpathSync(mkdtempSync(join(tmpdir(), 'krate-control-')));
const results = [];
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const record = { reference: sha(readFileSync(before)), candidate: sha(readFileSync(after)), results, passed: false };
const write = (path, data) => {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), data);
};
const page = slug => readFileSync(join(root, 'dist', slug, 'index.html'), 'utf8');
const sources = ['krate.config.ts', 'src', 'public'];
function snapshot(dir, paths) {
  const files = {};
  function visit(path) {
    for (const f of readdirSync(join(dir, path), {withFileTypes: true}).sort((a,b) => a.name.localeCompare(b.name))) {
      const key = path + '/' + f.name;
      if (f.isDirectory()) visit(key);
      else {
        assert.ok(f.isFile(), 'Unexpected non-file at '+key);
        files[key] = sha(readFileSync(join(dir, key)));
      }
    }
  }
  for (const path of paths) {
    if (path === 'krate.config.ts') files[path] = sha(readFileSync(join(dir,path)));
    else if (existsSync(join(dir,path))) visit(path);
  }
  return files;
}
const digest = value => sha(JSON.stringify(value));
function diagnostics(text, dir) {
  // Keep the complete diagnostic text and relative paths. Only drop known
  // progress lines and the elapsed time from the check summary.
  return stripVTControlCharacters(text).replaceAll(dir, '<site>').split(/\r?\n/)
    .filter(line => !/^ {2}(?:Building <site> -> |[>*] | {2}\+ |Done! (?:\d+ pages? )?\(built in )/.test(line))
    .map(line => line.replace(/(Checks: \d+ error\(s\) - \d+ warning\(s\)) in [\d.]+(?:µs|ms|s)$/, '$1'))
    .filter(line => line.trim());
}
function execute(cli, dir, stage, command, invalid) {
  const authored = () => {
    const files = snapshot(dir, sources);
    delete files['src/krate-content.d.ts'];
    delete files['src/krate-env.d.ts'];
    return files;
  };
  const inputs = authored();
  const start = performance.now();
  const args = command === 'build' ? ['build','--no-summary'] : [command];
  const r = spawnSync(resolve(cli), args, {
    encoding: 'utf8', cwd: dir, timeout: 60000,
    env: { ...process.env, NO_COLOR: '1', SOURCE_DATE_EPOCH: '1700000000' }
  });
  if (r.error) throw r.error;
  const ms = Math.round(performance.now()-start);
  if (r.signal || (invalid ? r.status === 0 : r.status !== 0)) {
    throw new Error(stage+' failed\n'+r.stdout.slice(-800)+'\n'+r.stderr.slice(-800));
  }
  const messages = {stdout:diagnostics(r.stdout,dir), stderr:diagnostics(r.stderr,dir)};
  if (invalid) assert.match(JSON.stringify(messages), /docs\/three\.md: missing required field/);
  assert.deepEqual(authored(),inputs,stage+' modified inputs');
  const files = snapshot(dir,['dist']);
  for (const file of ['src/krate-content.d.ts', 'src/krate-env.d.ts']) {
    if (existsSync(join(dir,file))) files[file] = sha(readFileSync(join(dir,file)));
  }
  const blobs = semantic ? readTree(dir, ['dist', 'src/krate-content.d.ts', 'src/krate-env.d.ts']) : undefined;
  return {stage,ms,status:r.status,inputs,files,messages,blobs};
}
// The original CLI printed this warning at the end of "/" with severity
// off. The corrected default counts it and sorts it before seo/og. Only
// accept this one transition, with the same rule, route, text and hint.
function expectedDiagnostics(baseline) {
  const out = structuredClone(baseline.messages);
  const lines = out.stdout;
  const heading = lines.indexOf('  Quality report (0 error(s) - 19 warning(s))');
  if (baseline.stage !== 'quality check' || heading === -1) return out;
  const end = lines.indexOf('  Checks: 0 error(s) - 19 warning(s)');
  const duplicate = lines.indexOf('    ! seo/duplicate-meta  duplicate <title> shared by 3 pages: "Krate App"');
  const beforeOG = lines.findIndex(line => line.startsWith('    ! seo/og '));
  assert.ok(end > duplicate && duplicate > beforeOG && beforeOG > heading);
  assert.equal(lines[duplicate+1], '        -> hint: Give each page a unique title (routes: /, /three, /two).');
  assert.equal(lines[duplicate+2], '  /three');
  assert.equal(lines.filter(line => line.startsWith('    ! ')).length, 20);
  for (const index of [heading,end]) lines[index] = lines[index].replace('19 warning(s)', '20 warning(s)');
  lines.splice(beforeOG,0,...lines.splice(duplicate,2));
  return out;
}

function run(cli, checkClean) {
  const calls = [];
  const invoke = (stage, command = 'build', invalid = false) => {
    const call = execute(cli,root,stage,command,invalid);
    if (checkClean) {
      const clean = realpathSync(mkdtempSync(join(tmpdir(), 'krate-clean-')));
      try {
        for (const path of sources) cpSync(join(root,path),join(clean,path),{recursive:true});
        const fresh = execute(cli,clean,stage,command,invalid);
        assert.deepEqual(fresh.inputs,call.inputs,stage+' clean inputs');
        assert.equal(fresh.status,call.status,stage+' clean status');
        assert.deepEqual(fresh.messages,call.messages,stage+' clean diagnostics');
        // The change journal describes the preceding build. Compare it
        // exactly between binaries with matching histories below.
        const history = 'dist/.krate/changes.json';
        const emitted = ({[history]: _journal, ...files}) => files;
        // A compiler that stages its output publishes nothing when a build
        // fails, so a failed build of a fresh copy has no output while the
        // incremental project keeps its previous output (checked below).
        if (!(semantic && invalid)) assert.deepEqual(emitted(fresh.files),emitted(call.files),stage+' clean artifacts');
        call.cleanMs = fresh.ms;
      } finally {
        rmSync(clean,{recursive:true,force:true});
      }
    }
    calls.push(call);
  };
  write('krate.config.ts', 'export default {output:"static",outDir:"dist",pagesDir:"src/pages",publicDir:"public",content:{docs:{dir:"src/content/docs",schema:{title:{type:"string",required:true}}}}}');
  write('src/pages/index.tsx', 'import "../theme.css"; export default function Home(){return <main><h1>Plain page</h1></main>}');
  write('src/theme.css', 'h1{color:#123456}');
  write('public/note.txt', 'public copy');
  write('public/palette.bin',Buffer.from([0,255,13,10,128]));
  invoke('static');
  assert.match(page(''),/Plain page/);
  assert.equal(readFileSync(join(root,'dist/note.txt'),'utf8'),'public copy');
  write('src/pages/index.tsx','import "../theme.css";import {getCollection} from "krate/content"; export default function Home(){return <main>{getCollection("docs").map(p=><h1>{p.data.title}</h1>)}</main>}');
  write('src/pages/[slug].tsx', 'import {getCollection} from "krate/content"; export function generateStaticParams(){return getCollection("docs").map(p=>({slug:p.slug}))} export default function Detail(props:{params:{slug:string}}){const entry=getCollection("docs").find(p=>p.slug===props.params.slug);return <main><h1>{entry.data.title}</h1><article dangerouslySetInnerHTML={{__html:entry.html}}/></main>}');
  const doc = (slug,title,body) => write('src/content/docs/'+slug+'.md', '---\ntitle: "'+title+'"\n---\n\n'+body+'\n');
  doc('one','First','Body one');doc('two','Second','Body two');
  invoke('collection');
  assert.match(page('one'),/Body one/);assert.match(page('two'),/Body two/);
  invoke('unchanged');
  doc('one','First','Revised **body**');
  invoke('body edit');
  assert.match(page('one'),/Revised/);assert.doesNotMatch(page('two'),/Revised/);
  doc('two','New heading','Body two');
  invoke('metadata edit');
  assert.match(page(''),/New heading/);assert.match(page('two'),/New heading/);
  write('src/theme.css','h1{color:#654321}');
  invoke('stylesheet edit');
  write('public/palette.bin',Buffer.from([0,255,13,10,129]));
  invoke('binary edit');
  assert.deepEqual(readFileSync(join(root,'dist/palette.bin')),Buffer.from([0,255,13,10,129]));
  rmSync(join(root,'src/content/docs/one.md'));
  doc('three','Third','Body three');
  invoke('add and remove');
  assert.ok(!existsSync(join(root,'dist/one/index.html')));assert.match(page('three'),/Body three/);
  invoke('quality check','check');
  write('src/content/docs/three.md','---\nother: invalid\n---\nMissing title\n');
  invoke('reject invalid content','build',true);
  doc('three','Third','Recovered');
  invoke('recover');
  assert.match(page('three'),/Recovered/);
  rmSync(join(root,'.krate'),{recursive:true,force:true});
  rmSync(join(root,'dist'),{recursive:true,force:true});
  invoke('clean rebuild');
  assert.match(page('three'),/Recovered/);
  return calls;
}
try {
  const baseline=run(before);
  for (const path of readdirSync(root)) rmSync(join(root,path),{recursive:true,force:true});
  const candidate=run(after,true);
  for (const [i,b] of baseline.entries()) {
    const c=candidate[i];
    const summary={stage:b.stage,referenceMs:b.ms,candidateMs:c.ms,cleanMs:c.cleanMs,files:Object.keys(b.files).length,exit:b.status};
    assert.equal(c.stage,b.stage);
    assert.deepEqual(c.inputs,b.inputs,b.stage+' changed inputs');
    assert.equal(c.status,b.status,b.stage);
    if (semantic) {
      const verdict = compareStage(b, c, candidate[i-1]);
      results.push({...summary,...verdict.sizes,problems:verdict.problems.length,notes:verdict.notes});
      if (verdict.problems.length) throw new Error(b.stage+' differs in meaning:\n  - '+verdict.problems.join('\n  - '));
      continue;
    }
    assert.deepEqual(c.messages,expectedDiagnostics(b),b.stage+' changed diagnostics');
    assert.deepEqual(c.files,b.files,b.stage+' changed emitted files');
    results.push({...summary,inputs:digest(b.inputs),artifacts:digest(b.files),referenceDiagnostics:digest(b.messages),candidateDiagnostics:digest(c.messages)});
  }
  record.passed=true;
  console.table(results,semantic ? ['stage','exit','referenceBytes','candidateBytes','problems'] : ['stage','referenceMs','candidateMs','cleanMs','files','exit']);
} finally {
  rmSync(root,{recursive:true,force:true});
  record.mode = semantic ? 'semantic' : 'bytes';
  if (report) writeFileSync(report,JSON.stringify(record,null,2)+'\n',{flag:'wx'});
}
