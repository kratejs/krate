#!/usr/bin/env node
/**
 * Generates the embedded API runtime compatibility reference page from the
 * ledger the compiler embeds (packages/native/jsruntime/compat.json).
 *
 * Usage:
 *   node scripts/sync-runtime-compat.mjs           # write the page
 *   node scripts/sync-runtime-compat.mjs --check   # exit 1 if the page is stale
 *
 * scripts/sync-krate-docs.mjs --check also fails when the page is stale.
 */

import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const ledgerPath = path.join(root, 'packages/native/jsruntime/compat.json');
export const pagePath = path.join(root, 'packages/web/src/content/docs/reference/api-runtime-compat.md');

const labels = {
  supported: 'Supported',
  partial: 'Partial',
  'not-supported': 'Not supported',
  'by-design': 'By design',
};

function cell(value) {
  return String(value || '').replaceAll('|', '\\|').replaceAll('\n', ' ');
}

function code(api) {
  return '`' + api + '`';
}

/** Renders the reference page for a parsed ledger. */
export function renderRuntimeCompat(ledger) {
  const lines = [
    '---',
    'title: API Runtime Compatibility',
    'order: 6',
    'description: Which Web APIs and Node globals the embedded JavaScript engine has, for server code and for host code of native apps.',
    '---',
    '',
    '<!-- Generated from packages/native/jsruntime/compat.json by',
    '     scripts/sync-runtime-compat.mjs. Do not edit by hand; edit the ledger and',
    '     run pnpm sync:docs. -->',
    '',
    '# API Runtime Compatibility',
    '',
    'Krate has a JavaScript engine of its own, Opon. It runs server code inside the',
    'server when `ssr.apiRuntime`, `ssr.middlewareRuntime` or `ssr.ssrRuntime` is',
    '`"opon"` (see [API routes](/docs/features/api-routes/#running-routes-inside-the-server-opon)),',
    'and TypeScript host code of [native apps](/docs/native/). The tables list what',
    'both have, and [On the server](#on-the-server) what server code has besides.',
    'They come from a ledger; the tests it names are those of the Go version, whose',
    'scripts the engine still uses.',
    '',
    '## On the server',
    '',
    'Server code has everything below, and:',
    '',
    '| API | |',
    '|---|---|',
    '| `ReadableStream` | also `tee`, `pipeTo` and `pipeThrough`; no BYOB readers |',
    '| `WritableStream`, `TransformStream`, `TextEncoderStream`, `TextDecoderStream` | yes |',
    '| `Request` and `Response` | bodies that stream both ways, and `clone()` of them |',
    '| `fetch` | answers stream; redirects, `gzip`, `deflate` and `br`; HTTP/1.1 and TLS with the certificates of Mozilla and `NODE_EXTRA_CA_CERTS`. A request body that is a stream is read before it is sent |',
    '| `crypto.subtle` | also AES-GCM (128 and 256 bits, IVs of 12 bytes), HKDF, and signatures: RSASSA-PKCS1-v1_5, RSA-PSS, ECDSA (P-256 with SHA-256, P-384 with SHA-384) and Ed25519; keys as `raw`, `jwk`, `spki` and `pkcs8`. `generateKey` makes AES-GCM, HMAC and Ed25519 keys |',
    '| `Buffer` | `from`, `alloc`, `concat`, `compare`, `byteLength`; `toString`, `slice`, `equals`, `copy`, `write`, `fill`, `indexOf` and reading and writing numbers |',
    '| `Intl` | all of it, with the data of common locales; `toLocaleString()` and the like use it |',
    '| `process` | `env`, `cwd()`, `nextTick`, `hrtime`, `uptime()`, `platform`, `arch`, `pid`, `stdout.write`, `emitWarning`; `versions` is empty |',
    '| `node:async_hooks` | `AsyncLocalStorage`, `AsyncResource` |',
    '| `node:crypto` | `createHash` and `createHmac` (SHA-1, 256, 384, 512), `createCipheriv` and `createDecipheriv` (AES-GCM), `pbkdf2`, `hkdfSync`, `randomBytes`, `randomInt`, `randomUUID`, `randomFillSync`, `timingSafeEqual`, `webcrypto` |',
    '| `node:assert`, `buffer`, `events`, `module`, `path`, `perf_hooks`, `process`, `querystring`, `string_decoder`, `timers`, `timers/promises`, `url`, `util` | their common functions; `path` is the POSIX one |',
    '',
    'Other modules of Node are not there, and neither are `WebAssembly`,',
    '`WebSocket`, `EventSource`, `Worker` and `CompressionStream`. The build refuses',
    'code that needs them ([`KR7160`](/docs/reference/diagnostics/#kr7160)), with the',
    'file and the line, unless it says `export const runtime = "nodejs"`.',
    '',
    'Each feature group is installed the first time code reads one of its globals.',
    '',
    `Coverage: ${ledger.denominator}`,
    '',
    '## Status key',
    '',
    '- **Supported** - implemented and covered by the listed tests.',
    '- **Partial** - implemented with the limits given in the notes.',
    '- **Not supported** - undefined, or a stub that throws `NotSupportedError`.',
    '- **By design** - handled another way on purpose.',
    '',
  ];
  const features = Object.keys(ledger.features);
  const counts = {};
  for (const row of ledger.rows) counts[row.status] = (counts[row.status] || 0) + 1;
  lines.push(
    '## Summary',
    '',
    '| Status | APIs |',
    '|---|---|',
    ...Object.keys(labels).map((s) => `| ${labels[s]} | ${counts[s] || 0} |`),
    '',
  );
  for (const name of features) {
    const rows = ledger.rows.filter((r) => r.feature === name);
    if (rows.length === 0) continue;
    const f = ledger.features[name];
    lines.push(`## ${f.title}`, '', `${f.description} Feature group: \`${name}\`.`, '');
    lines.push('| API | Status | Notes | Instead | Tests |', '|---|---|---|---|---|');
    for (const r of rows) {
      const tests = (r.tests || []).map(code).join(', ');
      lines.push(
        `| ${code(r.api)} | ${labels[r.status] || r.status} | ${cell(r.notes)} | ${cell(r.hint)} | ${cell(tests)} |`,
      );
    }
    lines.push('');
  }
  lines.push(
    '## See also',
    '',
    '- [API Routes](/docs/features/api-routes/)',
    '- [Middleware](/docs/features/middleware/)',
    '- [Diagnostic codes](/docs/reference/diagnostics/)',
    '',
  );
  return lines.join('\n');
}

/** Returns true when the page on disk matches the ledger. */
export function runtimeCompatInSync() {
  const want = renderRuntimeCompat(JSON.parse(fs.readFileSync(ledgerPath, 'utf8')));
  const got = fs.existsSync(pagePath) ? fs.readFileSync(pagePath, 'utf8').replaceAll('\r\n', '\n') : '';
  return got === want;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.includes('--check')) {
    if (!runtimeCompatInSync()) {
      console.error('runtime-compat: generated docs are stale; run pnpm sync:docs');
      process.exit(1);
    }
    console.log('runtime-compat: docs are in sync');
  } else {
    const ledger = JSON.parse(fs.readFileSync(ledgerPath, 'utf8'));
    fs.writeFileSync(pagePath, renderRuntimeCompat(ledger));
    console.log(`runtime-compat: wrote ${path.relative(root, pagePath)}`);
  }
}
