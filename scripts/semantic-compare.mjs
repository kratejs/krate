// Semantic comparison of two builds of one project, for the standalone
// control's --semantic mode. A different compiler may emit other bytes and
// other hashed file names; the rule is that the candidate keeps the
// meaning (the same pages with the same text, structure, head metadata
// and styles, the same plain files and the same diagnostics) and that no
// page grows: each page's HTML plus the scripts and stylesheets it loads
// is the same size or smaller.
import { readFileSync, readdirSync, existsSync, statSync } from 'node:fs';
import { join } from 'node:path';

/** Reads files (or every file under directories) as Buffers by path. */
export function readTree(dir, paths) {
  const out = {};
  const visit = rel => {
    const abs = join(dir, rel);
    if (!existsSync(abs)) return;
    if (statSync(abs).isDirectory()) {
      for (const f of readdirSync(abs).sort()) visit(rel + '/' + f);
    } else {
      out[rel] = readFileSync(abs);
    }
  };
  for (const p of paths) visit(p);
  return out;
}

// Compiler-internal records (publication, change journal, route manifest)
// and precompressed copies of other files are not compared.
const internal = path => path.includes('/.krate/') || /\.(br|gz)$/.test(path);
const hashed = path => /\/assets\//.test(path) || /[.-][0-9A-Za-z_]{6,}\.(js|css|mjs)$/.test(path);

function textOf(html) {
  return html
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/<(script|style|template)\b[\s\S]*?<\/\1>/gi, ' ')
    .replace(/<[^>]+>/g, ' ')
    .replace(/&nbsp;/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function attrs(tag) {
  const out = {};
  for (const m of tag.matchAll(/([\w:-]+)(?:\s*=\s*("[^"]*"|'[^']*'|[^\s"'>]+))?/g)) {
    out[m[1].toLowerCase()] = (m[2] || '').replace(/^["']|["']$/g, '');
  }
  return out;
}

/** The body's element structure: tag names in document order, without
 * scripts, styles and the compiler's own markers. */
function structure(html) {
  const body = html.replace(/^[\s\S]*?<body\b[^>]*>/i, '').replace(/<\/body>[\s\S]*$/i, '');
  return [...body.replace(/<!--[\s\S]*?-->/g, '').replace(/<(script|style|template)\b[\s\S]*?<\/\1>/gi, '').matchAll(/<([a-zA-Z][\w-]*)/g)]
    .map(m => m[1].toLowerCase())
    .filter(t => !['script', 'style', 'link', 'meta', 'noscript', 'krate-island'].includes(t));
}

/** Head metadata: title, named and property metas, canonical/icon/manifest links. */
function headMeta(html) {
  const head = (html.match(/<head\b[^>]*>([\s\S]*?)<\/head>/i) || [])[1] || '';
  const out = [];
  const title = head.match(/<title>([\s\S]*?)<\/title>/i);
  if (title) out.push('title=' + title[1].trim());
  for (const m of head.matchAll(/<meta\b[^>]*>/gi)) {
    const a = attrs(m[0]);
    const key = a.name || a.property || (a.charset !== undefined ? 'charset' : a['http-equiv']);
    if (key && key !== 'krate-build' && key !== 'generator') out.push(key + '=' + (a.content ?? a.charset ?? ''));
  }
  for (const m of head.matchAll(/<link\b[^>]*>/gi)) {
    const a = attrs(m[0]);
    if (['canonical', 'icon', 'manifest', 'alternate', 'apple-touch-icon'].includes(a.rel)) out.push(a.rel + '=' + a.href);
  }
  return out.sort();
}

/** The CSS rules a page applies (linked and inline), whitespace-free. */
function cssRules(html, files) {
  let css = '';
  for (const m of html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/gi)) css += m[1];
  for (const m of html.matchAll(/<link\b[^>]*>/gi)) {
    const a = attrs(m[0]);
    if (a.rel === 'stylesheet' && a.href) {
      const f = files['dist' + a.href.split(/[?#]/)[0]];
      if (f) css += f.toString('utf8');
    }
  }
  return css
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/\s+/g, '')
    .replace(/;}/g, '}')
    .split('}')
    .filter(Boolean)
    .sort();
}

/** The page plus every script and stylesheet it loads, in bytes. */
function weight(html, files) {
  let bytes = Buffer.byteLength(html);
  const seen = new Set();
  const add = url => {
    const key = 'dist' + url.split(/[?#]/)[0];
    if (seen.has(key) || !files[key]) return;
    seen.add(key);
    bytes += files[key].length;
    // Static imports of an ES module chunk load with it.
    if (key.endsWith('.js') || key.endsWith('.mjs')) {
      for (const m of files[key].toString('utf8').matchAll(/(?:^|[;\n}])\s*import\s*(?:[^'"]*?from\s*)?["']([^"']+)["']/g)) {
        const dep = m[1];
        if (dep.startsWith('/')) add(dep);
        else if (dep.startsWith('.')) add(new URL(dep, 'http://x' + url).pathname);
      }
    }
  };
  for (const m of html.matchAll(/<(?:script|link)\b[^>]*>/gi)) {
    const a = attrs(m[0]);
    const url = a.src || (['stylesheet', 'modulepreload'].includes(a.rel) ? a.href : '');
    if (url && url.startsWith('/')) add(url);
  }
  return bytes;
}

/** The declaration lines of a .d.ts file with the files it references
 * inlined, without comments and blank lines. */
function declarations(path, files, seen = new Set()) {
  const out = new Set();
  if (seen.has(path) || !files[path]) return out;
  seen.add(path);
  const dir = path.slice(0, path.lastIndexOf('/') + 1);
  for (const raw of files[path].toString('utf8').split('\n')) {
    const line = raw.trim();
    const ref = line.match(/^\/\/\/\s*<reference\s+path="([^"]+)"\s*\/>$/);
    if (ref) {
      const target = (dir + ref[1]).replace(/\/\.\//g, '/');
      for (const l of declarations(target, files, seen)) out.add(l);
      continue;
    }
    if (!line || line.startsWith('//')) continue;
    out.add(line);
  }
  return out;
}

/** The first line where two texts differ, both sides. */
function firstDiff(a, b) {
  const la = a.split('\n');
  const lb = b.split('\n');
  for (let i = 0; i < Math.max(la.length, lb.length); i++) {
    if (la[i] !== lb[i]) return `line ${i + 1}: reference ${JSON.stringify((la[i] ?? '').slice(0, 160))}, candidate ${JSON.stringify((lb[i] ?? '').slice(0, 160))}`;
  }
  return 'whitespace only';
}

function diagnosticFindings(messages) {
  // What each finding says (rule or code, file and text), not how a
  // compiler frames it: location prefixes ("file:line:col: ", "Content
  // error: "), progress and the build-failed summary (the exit status
  // carries it) are left out; repeated findings count once.
  const out = new Set();
  for (const raw of [...messages.stdout, ...messages.stderr]) {
    let l = raw.trim().replace(/\s+/g, ' ');
    if (!/^[!x] |KR\d{4}|missing required field|\b(error|warning)\b/i.test(l)) continue;
    if (/^Build error:/i.test(l)) continue;
    l = l.replace(/^[^\s:]+:\d+:\d+: /, '').replace(/^(Content|Config) error: /i, '');
    out.add(l);
  }
  return [...out].sort();
}

/**
 * Compares a reference stage with the candidate's. Returns the problems
 * (meaning or size that differ), notes and the totals.
 */
export function compareStage(ref, cand) {
  const problems = [];
  const notes = [];
  if (ref.status !== cand.status) problems.push(`exit ${cand.status}, reference ${ref.status}`);
  if (JSON.stringify(ref.inputs) !== JSON.stringify(cand.inputs)) problems.push('the build changed its inputs differently');
  const rd = diagnosticFindings(ref.messages);
  const cd = diagnosticFindings(cand.messages);
  if (JSON.stringify(rd) !== JSON.stringify(cd)) {
    problems.push('diagnostics differ:\n      reference: ' + rd.join(' | ') + '\n      candidate: ' + cd.join(' | '));
  }
  const rf = ref.blobs;
  const cf = cand.blobs;
  if (ref.status !== 0 && cand.status !== 0) {
    // Both builds failed: what is left in the output directory is each
    // compiler's policy (krate-rs keeps the previous output), not the
    // project's meaning.
    notes.push('both builds failed; output not compared');
    return { problems, notes, sizes: { referenceBytes: 0, candidateBytes: 0 } };
  }
  const plain = files => Object.keys(files).filter(p => !internal(p) && !hashed(p)).sort();
  const rp = plain(rf);
  const cp = plain(cf);
  for (const p of rp) if (!cf[p]) problems.push('missing ' + p);
  for (const p of cp) if (!rf[p]) problems.push('extra ' + p);
  let refBytes = 0;
  let candBytes = 0;
  for (const p of rp.filter(p => cf[p])) {
    const a = rf[p];
    const b = cf[p];
    if (p.endsWith('.d.ts')) {
      // Types: the same declarations, whether a file inlines a sibling's
      // or references it (/// <reference path>); comments aside.
      const [da, db] = [declarations(p, rf), declarations(p, cf)];
      const missing = [...da].filter(l => !db.has(l));
      if (missing.length) problems.push(p + ' lacks declarations: ' + missing.slice(0, 4).join(' | '));
      continue;
    }
    if (!p.endsWith('.html')) {
      if (p.endsWith('.txt') || p.endsWith('.xml') || p.endsWith('.json')) {
        const norm = buf => buf.toString('utf8').replace(/\s+/g, ' ').trim();
        if (norm(a) !== norm(b)) problems.push(p + ' differs: ' + firstDiff(a.toString('utf8'), b.toString('utf8')));
      } else if (!a.equals(b)) {
        problems.push(p + ' differs');
      }
      continue;
    }
    const [ra, rb] = [a.toString('utf8'), b.toString('utf8')];
    if (textOf(ra) !== textOf(rb)) problems.push(p + ': text differs\n      reference: ' + textOf(ra).slice(0, 200) + '\n      candidate: ' + textOf(rb).slice(0, 200));
    if (JSON.stringify(structure(ra)) !== JSON.stringify(structure(rb))) problems.push(p + ': element structure differs (' + structure(ra).join(',') + ' / ' + structure(rb).join(',') + ')');
    const [ma, mb] = [headMeta(ra), headMeta(rb)];
    const missingMeta = ma.filter(m => !mb.includes(m));
    if (missingMeta.length) problems.push(p + ': head lacks ' + missingMeta.join(', '));
    const extraMeta = mb.filter(m => !ma.includes(m));
    if (extraMeta.length) notes.push(p + ': head adds ' + extraMeta.join(', '));
    const [ca, cb] = [cssRules(ra, rf), cssRules(rb, cf)];
    if (JSON.stringify(ca) !== JSON.stringify(cb)) problems.push(p + ': styles differ (' + ca.join('}') + ' / ' + cb.join('}') + ')');
    const [wa, wb] = [weight(ra, rf), weight(rb, cf)];
    refBytes += wa;
    candBytes += wb;
    if (wb > wa) problems.push(`${p}: ${wb} bytes with its scripts and styles, reference ${wa}`);
  }
  return { problems, notes, sizes: { referenceBytes: refBytes, candidateBytes: candBytes } };
}
