import { test } from 'node:test';
import assert from 'node:assert/strict';
import { compareStage } from './semantic-compare.mjs';

const page = (body, css = '/a.css') =>
  Buffer.from(`<!DOCTYPE html><html><head><title>T</title><meta name="description" content="d"><link rel="stylesheet" href="${css}"></head><body><main>${body}</main></body></html>`);

const stage = (blobs, extra = {}) => ({
  stage: 's',
  status: 0,
  inputs: {},
  messages: { stdout: [], stderr: [] },
  blobs,
  ...extra,
});

test('other bytes and hashed names with the same meaning pass', () => {
  // Markers, another hashed name and minified CSS: smaller overall.
  const ref = stage({ 'dist/index.html': page('<h1>Hi</h1>', '/assets/styles.abc123.css'), 'dist/assets/styles.abc123.css': Buffer.from('h1 {\n  color: red;\n}\n/* the heading */\n') });
  const cand = stage({ 'dist/index.html': page('<!--k:s0--><h1>Hi</h1><!--/k:s0-->', '/assets/s-xyz789.css'), 'dist/assets/s-xyz789.css': Buffer.from('h1{color:red}') });
  assert.deepEqual(compareStage(ref, cand).problems, []);
});

test('a larger page, other text, other styles or a missing file fail', () => {
  const ref = stage({ 'dist/index.html': page('<h1>Hi</h1>'), 'dist/a.css': Buffer.from('h1{color:red}'), 'dist/note.txt': Buffer.from('n') });
  const grown = stage({ 'dist/index.html': page('<h1>Hi</h1>   '), 'dist/a.css': Buffer.from('h1{color:red}'), 'dist/note.txt': Buffer.from('n') });
  assert.match(compareStage(ref, grown).problems.join('\n'), /bytes with its scripts and styles/);
  const text = stage({ 'dist/index.html': page('<h1>Ho</h1>'), 'dist/a.css': Buffer.from('h1{color:red}'), 'dist/note.txt': Buffer.from('n') });
  assert.match(compareStage(ref, text).problems.join('\n'), /text differs/);
  const style = stage({ 'dist/index.html': page('<h1>Hi</h1>'), 'dist/a.css': Buffer.from('h1{color:blue}'), 'dist/note.txt': Buffer.from('n') });
  assert.match(compareStage(ref, style).problems.join('\n'), /styles differ/);
  const missing = stage({ 'dist/index.html': page('<h1>Hi</h1>'), 'dist/a.css': Buffer.from('h1{color:red}') });
  assert.match(compareStage(ref, missing).problems.join('\n'), /missing dist\/note.txt/);
});

test('type files compare by declarations, references followed', () => {
  const content = 'declare module "krate/content" {\n  export const docs: string[];\n}\n';
  const ref = stage({ 'src/env.d.ts': Buffer.from('// generated\nexport {};\n' + content), 'src/content.d.ts': Buffer.from(content) });
  const cand = stage({ 'src/env.d.ts': Buffer.from('/// <reference path="./content.d.ts" />\nexport {};\n'), 'src/content.d.ts': Buffer.from(content) });
  assert.deepEqual(compareStage(ref, cand).problems, []);
  const lacking = stage({ 'src/env.d.ts': Buffer.from('export {};\n'), 'src/content.d.ts': Buffer.from(content) });
  assert.match(compareStage(ref, lacking).problems.join('\n'), /lacks declarations/);
});

test('findings compare by what they say', () => {
  const ref = stage({}, { status: 1, messages: { stdout: [], stderr: ['Build error: 1 content validation error(s):', 'Content error: docs: a.md: missing required field "title"'] } });
  const cand = stage({ 'dist/old.html': page('x') }, { status: 1, messages: { stdout: [], stderr: ['a.md:0:0: docs: a.md: missing required field "title"', 'Build error: the build failed; the previous output was kept'] } });
  assert.deepEqual(compareStage(ref, cand).problems, []);
  const other = stage({}, { status: 1, messages: { stdout: [], stderr: ['docs: a.md: missing required field "date"'] } });
  assert.match(compareStage(ref, other).problems.join('\n'), /diagnostics differ/);
});
