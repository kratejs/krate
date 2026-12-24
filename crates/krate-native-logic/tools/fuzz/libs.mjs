// Libraries of node_modules as programs: each bundled with a driver that calls
// its own functions with random inputs.
//
//   node libs.mjs <node_modules> <dir> [seed] [more node_modules]
//
// What the repository has not is taken from the second directory, installed
// there with `npm install --ignore-scripts`.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const [modules, out, seed = '1', more] = process.argv.slice(2);
const store = path.join(path.resolve(modules), '.pnpm');
const newest = (name) => {
  const prefix = name.replace('/', '+') + '@';
  const found = fs.readdirSync(store).filter((d) => d.startsWith(prefix)).sort((a, b) => a.localeCompare(b, 'en', { numeric: true }));
  if (!found.length) return more && fs.existsSync(path.join(more, name)) ? path.resolve(more) : null;
  return path.join(store, found.at(-1), 'node_modules');
};
const esbuild = createRequire(path.join(newest('esbuild'), 'x.js'))('esbuild');

// Every driver has these.
const COMMON = `
let S = ${seed} >>> 0;
const rnd = (n) => { S = (Math.imul(S, 1664525) + 1013904223) >>> 0; return (S >>> 8) % n; };
const pick = (l) => l[rnd(l.length)];
const bytes = (n) => Uint8Array.from({ length: n }, () => rnd(256));
const soft = (n) => Uint8Array.from({ length: n }, (_, i) => (i % 17 < 9 ? 97 + rnd(4) : rnd(3) * i));
const hex = (b) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
const word = (n, abc = 'abcdefgh XYZ_-.0123456789') => Array.from({ length: n }, () => abc[rnd(abc.length)]).join('');
const sum = (s) => { let h = 7; for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0; return s.length + ':' + h; };
const out = (name, f) => { try { const v = f(); const t = typeof v === 'string' ? v : show(v); LOG(name, t.length > 120 ? sum(t) : t); } catch (e) { caught(e); } };
`;

const LIBS = {
  semver: ['semver', `import s from 'semver';
const V = () => rnd(4) + '.' + rnd(4) + '.' + rnd(12) + pick(['', '', '-alpha', '-alpha.' + rnd(3), '-rc.1', '+build.' + rnd(9)]);
const R = () => pick(['^', '~', '>=', '<', '']) + V() + pick(['', ' || ' + rnd(4) + '.x', ' <' + V()]);
for (let i = 0; i < 60; i++) { const a = V(), b = V(), r = R();
  out('cmp', () => [s.compare(a, b), s.diff(a, b), s.satisfies(a, r), s.validRange(r), s.inc(a, pick(['major', 'minor', 'patch', 'prerelease'])), s.coerce(word(8, 'v1.2 x'))?.version, s.minVersion(r)?.version, s.intersects(r, R()), s.maxSatisfying([a, b, V()], r)]);
  if (i % 10 === 0) out('sort', () => s.rsort([a, b, V(), V(), V()]).join()); }`],
  color: ['color-convert', `import c from 'color-convert';
for (let i = 0; i < 60; i++) { const rgb = [rnd(256), rnd(256), rnd(256)];
  out('c', () => [c.rgb.hsl(rgb), c.rgb.hsv(rgb), c.rgb.hex(rgb), c.rgb.lab(rgb), c.rgb.xyz(rgb), c.rgb.cmyk(rgb), c.rgb.keyword(rgb), c.rgb.ansi256(rgb), c.rgb.hwb(rgb)].map((v) => String(v)).join(';'));
  out('r', () => String([c.hsl.rgb(c.rgb.hsl.raw(rgb)), c.lab.lch(c.rgb.lab.raw(rgb)), c.hex.rgb(word(6, '0123456789abcdefgh'))])); }`],
  hashes: ['@noble/hashes', `import { sha256, sha512, sha384 } from '@noble/hashes/sha2.js';
import { sha3_256, keccak_512, shake128 } from '@noble/hashes/sha3.js';
import { blake2b, blake2s } from '@noble/hashes/blake2.js';
import { blake3 } from '@noble/hashes/blake3.js';
import { sha1, md5, ripemd160 } from '@noble/hashes/legacy.js';
import { hmac } from '@noble/hashes/hmac.js';
import { pbkdf2 } from '@noble/hashes/pbkdf2.js';
import { scrypt } from '@noble/hashes/scrypt.js';
for (let i = 0; i < 8; i++) { const m = bytes(pick([0, 1, 55, 56, 64, 111, 112, 135, 136, 200, 1500]));
  for (const [n, h] of Object.entries({ sha256, sha512, sha384, sha3_256, keccak_512, shake128, blake2b, blake2s, blake3, sha1, md5, ripemd160 })) out(n, () => hex(h(m)));
  out('hmac', () => hex(hmac(sha256, bytes(rnd(90)), m))); }
out('pbkdf2', () => hex(pbkdf2(sha256, 'pass', 'salt', { c: 50, dkLen: 40 })));
out('scrypt', () => hex(scrypt('pass', 'salt', { N: 64, r: 4, p: 2, dkLen: 32 })));`],
  ciphers: ['@noble/ciphers', `import { gcm, ctr, cbc, siv } from '@noble/ciphers/aes.js';
import { chacha20poly1305, xchacha20poly1305 } from '@noble/ciphers/chacha.js';
import { xsalsa20poly1305 } from '@noble/ciphers/salsa.js';
for (let i = 0; i < 6; i++) { const m = bytes(rnd(300)), k = bytes(32);
  for (const [n, c, iv] of [['gcm', gcm, 12], ['ctr', ctr, 16], ['cbc', cbc, 16], ['siv', siv, 12], ['chacha', chacha20poly1305, 12], ['xchacha', xchacha20poly1305, 24], ['xsalsa', xsalsa20poly1305, 24]]) {
    out(n, () => { const nonce = bytes(iv); const e = c(k, nonce).encrypt(m); return hex(e) + (hex(c(k, nonce).decrypt(e)) === hex(m)); }); } }`],
  curves: ['@noble/curves', `import { secp256k1 } from '@noble/curves/secp256k1.js';
import { ed25519, x25519 } from '@noble/curves/ed25519.js';
import { p256 } from '@noble/curves/nist.js';
for (let i = 0; i < 2; i++) { const sk = bytes(32); sk[0] &= 127; const m = bytes(32);
  for (const [n, c] of [['k1', secp256k1], ['ed', ed25519], ['p256', p256]]) out(n, () => { const pk = c.getPublicKey(sk), sig = c.sign(m, sk); const b = sig.toCompactRawBytes?.() ?? sig; return hex(pk) + hex(b) + c.verify(sig, m, pk); });
  out('x', () => hex(x25519.getSharedSecret(sk, x25519.getPublicKey(m)))); }`],
  pako: ['pako', `import pako from 'pako';
for (let i = 0; i < 8; i++) { const m = soft(pick([0, 1, 100, 3000, 20000]));
  out('z', () => { const level = rnd(10); const d = pako.deflate(m, { level }); return level + ' ' + sum(hex(d)) + (hex(pako.inflate(d)) === hex(m)); });
  out('g', () => { const d = pako.gzip(m); return sum(hex(d.subarray(10))) + (hex(pako.ungzip(d)) === hex(m)) + sum(pako.inflateRaw(pako.deflateRaw(word(rnd(900))), { to: 'string' })); }); }`],
  fflate: ['fflate', `import * as f from 'fflate';
for (let i = 0; i < 8; i++) { const m = soft(pick([0, 5, 100, 4000, 40000]));
  out('d', () => { const level = rnd(10); const d = f.deflateSync(m, { level }); return level + ' ' + sum(hex(d)) + (hex(f.inflateSync(d)) === hex(m)); });
  out('g', () => sum(hex(f.gzipSync(m, { mtime: 0 }))) + ' ' + sum(hex(f.zlibSync(m))) + sum(f.strFromU8(f.strToU8(word(50) + '\\u00e9\\ud83d\\ude00'))));
  if (i < 3) out('zip', () => { const z = f.zipSync({ 'a.txt': [m, { mtime: '2020-01-01T00:00:00Z' }] }); return sum(hex(f.unzipSync(z)['a.txt'])); }); }`],
  zod: ['zod', `import { z } from 'zod';
const schema = z.object({ a: z.string().min(2).max(6).regex(/^[a-z]+$/), b: z.number().int().positive().optional(), c: z.array(z.union([z.string(), z.coerce.number()])).default([]), d: z.enum(['x', 'y']).catch('x'), e: z.string().transform((s) => s.length).pipe(z.number().max(4)), f: z.discriminatedUnion('k', [z.object({ k: z.literal(1), v: z.boolean() }), z.object({ k: z.literal(2), w: z.string().trim() })]) }).strict();
for (let i = 0; i < 40; i++) { const input = { a: word(rnd(8), 'abcz1'), b: pick([1, -1, 1.5, undefined, '2']), c: pick([undefined, ['1', 2, null], [word(2)], 'no']), d: pick(['x', 'z']), e: word(rnd(7)), f: pick([{ k: 1, v: true }, { k: 2, w: ' t ' }, { k: 3 }, null]) }; if (rnd(5) === 0) input.extra = 1;
  out('p', () => { const r = schema.safeParse(input); return r.success ? JSON.stringify(r.data) : sum(JSON.stringify(r.error.issues.map((x) => [x.code, x.path, x.message]))); }); }
out('email', () => ['a@b.co', 'x', 'a..b@c.de'].map((s) => z.email().safeParse(s).success).join() + z.iso.datetime().safeParse('2020-01-01T00:00:00Z').success + z.uuid().safeParse('x').success);`],
  entities: ['entities', `import { decodeHTML, decodeXML, encodeHTML, escapeUTF8, encodeXML } from 'entities';
const bits = ['&', 'amp;', '#', 'x', '41;', '128;', 'lt', 'notin;', 'not', '<', '>', '"', "'", '\\u00e9', '\\ud83d\\ude00', ' ', 'zz', '1114112;', 'fjlig;', '=', ';'];
for (let i = 0; i < 80; i++) { const s = Array.from({ length: rnd(12) }, () => pick(bits)).join(''); out('e', () => [decodeHTML(s), decodeXML(s), encodeHTML(s), escapeUTF8(s), encodeXML(s)].join('|')); }`],
  magic: ['magic-string', `import M from 'magic-string';
for (let i = 0; i < 30; i++) { const src = word(30 + rnd(30), 'abc \\n\\t;'); out('m', () => { const m = new M(src); for (let k = 0; k < 8; k++) { const a = rnd(src.length), b = a + 1 + rnd(src.length - a); try { pick([() => m.overwrite(a, b, word(3)), () => m.remove(a, b), () => m.appendLeft(a, word(2)), () => m.prependRight(a, word(2)), () => m.move(a, b, rnd(src.length)), () => m.indent(), () => m.trim(), () => m.update(a, b, 'u'), () => m.append(word(2))])(); } catch (e) { caught(e); } } return m.toString() + sum(JSON.stringify(m.generateMap({ hires: rnd(2) === 1, source: 'a.js', includeContent: true }))) + m.slice(0, rnd(5)); }); }`],
  postcss: ['postcss', `import postcss from 'postcss';
const sel = () => pick(['a', '.b', '#c > d', ':root', 'e::before', '@media (x: 1px)', '@supports (y)']);
const decl = () => pick(['color: red', '--x: {a:b}', 'margin:0 !important', 'content: "};"', '/* c */', 'w : calc(1px + 2px)', '*zoom:1']);
for (let i = 0; i < 25; i++) { let css = ''; for (let r = 0; r < 4; r++) { const s = sel(); css += s + (s[0] === '@' ? ' {' + sel().replace('@', '.') + '{' + decl() + '}}' : ' {' + decl() + ';' + decl() + '}') + pick(['', '\\n', '  ']); } if (rnd(6) === 0) css = css.slice(0, rnd(css.length));
  out('css', () => { const root = postcss.parse(css); let n = []; root.walk((x) => { n.push(x.type + (x.prop || x.selector || x.name || '')); }); root.walkDecls((d) => { d.value = d.value.toUpperCase(); }); root.walkRules((r) => { r.selectors = r.selectors.map((s) => '.p ' + s); }); return n.join() + sum(root.toString()); }); }`],
  twmerge: ['tailwind-merge', `import { twMerge, twJoin } from 'tailwind-merge';
const c = () => pick(['', 'hover:', 'md:', 'dark:md:', '!', '-']) + pick(['p-', 'px-', 'm-', 'text-', 'bg-', 'w-', 'border-', 'rounded-', 'flex-', 'gap-x-', 'inset-', 'font-', 'shadow-', 'grid-cols-']) + pick(['1', '4', 'full', 'red-500', 'lg', '[3px]', 'bold', 'auto', '1/2', '(--v)']);
for (let i = 0; i < 120; i++) out('tw', () => twMerge(twJoin(c(), c(), rnd(2) && c()), [c(), [c()]], c()));`],
  bytes: ['pretty-bytes', `import p from 'pretty-bytes';
for (let i = 0; i < 80; i++) { const n = pick([rnd(1000), rnd(1e9), -rnd(1e6), 1e24 + rnd(9), 0, 0.4, 999, 1000, 1023, 1024]); out('b', () => [p(n), p(n, { bits: true }), p(n, { binary: true, signed: true }), p(n, { maximumFractionDigits: 1 })].join()); }`],
  buffer: ['buffer', `import { Buffer } from 'buffer';
for (let i = 0; i < 25; i++) { const b = Buffer.from(bytes(rnd(40)));
  out('enc', () => ['hex', 'base64', 'utf8', 'latin1', 'ascii', 'ucs2'].map((e) => sum(b.toString(e)) + sum(Buffer.from(b.toString(e), e).toString('hex'))).join());
  out('num', () => { const w = Buffer.alloc(16); w.writeUInt32LE(rnd(1e9) * 3, 0); w.writeInt16BE(-rnd(30000), 4); w.writeDoubleLE(rnd(1000) / 7, 8); w.writeFloatBE?.(1.1, 4); return w.toString('hex') + [w.readUInt32BE(0), w.readInt8(3), w.readDoubleBE(8), w.readFloatLE(4), w.readUIntLE(1, 6), w.readIntBE(2, 5)].join(); });
  out('cmp', () => [b.indexOf(b[3] ?? 0), b.slice(2, 9).toString('hex'), Buffer.compare(b, Buffer.from(word(5))), Buffer.concat([b, b]).length, JSON.stringify(b.subarray(0, 3))].join()); }`],
  matrix: ['gl-matrix', `import { vec3, mat4, quat } from 'gl-matrix';
for (let i = 0; i < 30; i++) { const v = () => vec3.fromValues(rnd(20) - 10, rnd(20) / 3, rnd(9));
  out('m', () => { const m = mat4.create(); mat4.translate(m, m, v()); mat4.rotate(m, m, rnd(100) / 10, v()); mat4.scale(m, m, v()); const inv = mat4.invert(mat4.create(), m); const q = quat.fromEuler(quat.create(), rnd(360), rnd(360), rnd(360)); return mat4.str(m) + String(inv && mat4.str(inv)) + quat.str(quat.slerp(q, q, quat.create(), 0.3)) + vec3.str(vec3.transformMat4(vec3.create(), v(), m)) + mat4.determinant(m); }); }`],
  picomatch: ['picomatch', `import p from 'picomatch';
const part = () => pick(['a', 'b', '*', '**', '?', '{a,b}', '[ab]', '!(a)', '+(b)', '.d', 'c.js', '*.{js,ts}']);
for (let i = 0; i < 80; i++) { const g = [part(), part(), part()].slice(0, 1 + rnd(3)).join('/'); const paths = ['a', 'a/b', 'a/b/c.js', '.d', 'b/.d/a', 'ab', 'x.ts', 'bb/a'];
  out('g', () => { const m = p(g, { dot: rnd(2) === 1 }); return paths.filter((x) => m(x)).join() + '|' + p.makeRe(g).source.length + p.scan(g).base; }); }`],
  width: ['string-width', `import w from 'string-width';
const bits = ['a', ' ', '\\u001b[31m', '\\u001b[0m', '\\u4e00', '\\ud83d\\ude00', '\\u0301', '\\uff21', '\\t', '\\u200b', '\\ud83c\\udde9\\ud83c\\uddea'];
for (let i = 0; i < 80; i++) out('w', () => w(Array.from({ length: rnd(10) }, () => pick(bits)).join('')));`],
  timestring: ['timestring', `import t from 'timestring';
for (let i = 0; i < 60; i++) { const s = Array.from({ length: 1 + rnd(3) }, () => rnd(500) / pick([1, 10]) + pick(['ms', 's', 'm', 'h', 'd', 'w', 'mth', 'y', ' min', ' hours', 'x'])).join(pick([' ', '', ', '])); out('t', () => [t(s), t(s, pick(['ms', 'm', 'h', 'd', 'y']))].join()); }`],
  sourcemap: ['source-map-js', `import { SourceMapGenerator, SourceMapConsumer, SourceNode } from 'source-map-js';
for (let i = 0; i < 12; i++) out('s', () => { const g = new SourceMapGenerator({ file: 'o.js' }); let col = 0; for (let k = 0; k < 40; k++) g.addMapping({ generated: { line: 1 + (k >> 3), column: (col = (col + rnd(9)) % 80) }, original: { line: 1 + rnd(50), column: rnd(200) }, source: pick(['a.js', 'b.js']), name: pick([undefined, 'x', 'yy']) });
  const j = g.toJSON(), c = new SourceMapConsumer(j); const found = []; for (let k = 0; k < 10; k++) found.push(JSON.stringify(c.originalPositionFor({ line: 1 + rnd(5), column: rnd(80) }))); const n = SourceNode.fromStringWithSourceMap(word(200, 'ab\\n;'), c); return j.mappings + sum(found.join()) + sum(n.toString()); });`],
  clonedeep: ['lodash.clonedeep', `import d from 'lodash.clonedeep';
for (let i = 0; i < 20; i++) out('d', () => { const a = { n: rnd(9), l: [1, , { m: new Map([[1, { s: new Set([word(3)]) }]]) }], t: new Int16Array([rnd(70000)]), dt: new Date(rnd(1e6)), re: /a/g, b: Object(1), sym: { [Symbol.for('k')]: 1 } }; a.self = a; const c = d(a); return show(c) + (c.self === c) + (c.l !== a.l) + show([...c.l[2].m]) + show(c.t) + c.dt.getTime() + c.re.source + String(c.b) + (1 in c.l); });`],
  decimal: ['decimal.js', `import D from 'decimal.js';
const num = () => pick(['', '-']) + rnd(1e6) + pick(['', '.' + rnd(1e6), 'e' + (rnd(40) - 20), '.000001', '.5']);
for (let i = 0; i < 40; i++) { const a = new D(num()), b = new D(num());
  out('d', () => [a.plus(b), a.minus(b), a.times(b), b.isZero() ? 0 : a.div(b), b.isZero() ? 0 : a.mod(b), a.abs().sqrt(), a.toFixed(2), a.toDecimalPlaces(3, D.ROUND_HALF_EVEN), a.cmp(b), a.toSignificantDigits(5), a.abs().ln?.(), a.toNumber(), a.toExponential(4), a.toString(), a.abs().pow(rnd(5)), a.round(), a.floor()].map(String).join(';')); }
D.set({ precision: 40 }); out('p', () => [new D(1).div(7), new D(2).sqrt(), D.exp(1), new D('0.1').plus('0.2'), new D(10).pow(-7), D.sum(0.1, 0.2, 0.3)].map(String).join(';'));`],
  bignumber: ['bignumber.js', `import B from 'bignumber.js';
const num = () => pick(['', '-']) + rnd(1e9) + pick(['', '.' + rnd(1e9), 'e' + (rnd(30) - 15), '.005']);
for (let i = 0; i < 50; i++) { const a = new B(num()), b = new B(num());
  out('b', () => [a.plus(b), a.minus(b), a.times(b), a.div(b), a.mod(b), a.abs().sqrt(), a.toFixed(2), a.toFormat(3), a.dp(2, rnd(7)), a.comparedTo(b), a.toString(16), a.sd(4), a.toNumber(), a.integerValue(), a.pow(rnd(4)), a.toFraction(1000)].map(String).join(';')); }`],
  dinero: ['dinero.js', `import Dinero from 'dinero.js';
for (let i = 0; i < 50; i++) { const a = Dinero({ amount: rnd(1e7) - 5e6, currency: 'EUR' }), b = Dinero({ amount: rnd(1e5), currency: 'EUR' });
  out('m', () => [a.add(b).getAmount(), a.subtract(b).getAmount(), a.multiply(rnd(100) / 7).getAmount(), a.divide(1 + rnd(9), pick(['HALF_EVEN', 'HALF_UP', 'DOWN'])).getAmount(), a.percentage(rnd(101)).getAmount(), a.allocate([1, rnd(5), 3]).map((x) => x.getAmount()).join('/'), a.toUnit(), a.toRoundedUnit(1), a.greaterThan(b), a.isPositive(), JSON.stringify(a.toObject())].join(';')); }`],
  datefns: ['date-fns', `import * as f from 'date-fns';
for (let i = 0; i < 40; i++) { const a = new Date(rnd(2e9) * 997), b = new Date(rnd(2e9) * 991);
  out('f', () => [f.format(a, 'yyyy-MM-dd HH:mm:ss.SSS EEEE MMMM do, QQQ ww DDD a'), f.formatDistance(a, b), f.addMonths(a, rnd(30) - 15).toISOString(), f.differenceInCalendarDays(a, b), f.differenceInMonths(a, b), f.startOfWeek(a).toISOString(), f.endOfMonth(b).toISOString(), f.isLeapYear(a), f.getISOWeek(b), f.formatISO(a), f.formatRelative(a, b)].join(';'));
  out('p', () => [f.parse('2024-03-' + (1 + rnd(31)) + ' ' + rnd(30) + ':05', 'yyyy-MM-d H:mm', new Date(0)).getTime(), f.parseISO(pick(['2024-02-29', '2023-02-29T10:00:00Z', '2020-W05-3', '2021-001', 'bad'])).getTime(), f.intervalToDuration({ start: b, end: a }).days].join(';')); }`],
  dayjs: ['dayjs', `import d from 'dayjs';
import utc from 'dayjs/plugin/utc';
import rel from 'dayjs/plugin/relativeTime';
import custom from 'dayjs/plugin/customParseFormat';
d.extend(utc); d.extend(rel); d.extend(custom);
for (let i = 0; i < 40; i++) { const a = d(rnd(2e9) * 997), b = d(rnd(2e9) * 991); const u = () => pick(['day', 'month', 'year', 'week', 'hour']);
  out('d', () => [a.format('YYYY-MM-DD HH:mm:ss dddd MMM D, h:mm A Z'), a.add(rnd(90) - 45, u()).toISOString(), a.diff(b, u(), rnd(2) === 1), a.startOf(u()).valueOf(), a.endOf(u()).valueOf(), a.isBefore(b), a.from(b), a.utc().format(), a.daysInMonth(), d('15/0' + (1 + rnd(9)) + '/2024', 'DD/MM/YYYY').valueOf(), a.toJSON()].join(';')); }`],
  luxon: ['luxon', `import { DateTime, Duration, Interval } from 'luxon';
for (let i = 0; i < 20; i++) { const a = DateTime.fromMillis(rnd(2e9) * 997, { zone: 'utc' }), b = DateTime.fromMillis(rnd(2e9) * 991, { zone: 'utc' });
  out('l', () => [a.toISO(), a.toFormat('yyyy LL dd HH:mm:ss'), a.plus({ months: rnd(30) - 15, days: rnd(40) }).toISO(), a.diff(b, ['years', 'months', 'days']).toObject && JSON.stringify(a.diff(b, ['years', 'months', 'days']).toObject()), a.startOf('week').toISODate(), a.weekNumber, a.ordinal, a < b, Duration.fromMillis(rnd(1e9)).shiftTo('days', 'hours', 'minutes').toISO(), Interval.fromDateTimes(a < b ? a : b, a < b ? b : a).length('days')].join(';')); }`],
  uuid: ['uuid', `import { v3, v5, parse, stringify, validate, version, v4 } from 'uuid';
for (let i = 0; i < 40; i++) out('u', () => { const n = word(rnd(30)); const a = v5(n, v5.URL), b = v3(n, v3.DNS); const c = v4({ random: bytes(16) }); return [a, b, c, stringify(parse(a)), validate(b), version(c)].join(); });`],
  nanoid: ['nanoid', `import { customAlphabet, customRandom, urlAlphabet } from 'nanoid';
for (let i = 0; i < 40; i++) out('n', () => customRandom(word(2 + rnd(20), 'abcdefgh12345'), 1 + rnd(30), (n) => bytes(n))() + customRandom(urlAlphabet, 10, (n) => bytes(n))());`],
  yup: ['yup', `import * as y from 'yup';
const schema = y.object({ name: y.string().required().min(2).trim(), age: y.number().integer().positive().max(120), mail: y.string().email(), tags: y.array(y.string().lowercase()).max(3), when: y.date(), kind: y.mixed().oneOf(['a', 'b']).default('a'), nested: y.object({ x: y.number().when('y', ([v], s) => (v ? s.required() : s)), y: y.boolean() }) }).noUnknown();
for (let i = 0; i < 40; i++) { const input = { name: pick(['', ' a ', 'bob', undefined, 7]), age: pick([1, -1, '42', 'x', 200, 1.5]), mail: pick(['a@b.co', 'x', undefined]), tags: pick([['A', 'b'], ['1', '2', '3', '4'], 'no', undefined]), when: pick(['2024-02-29', 'nope', 0]), nested: { y: pick([true, false]), x: pick([undefined, 3]) } };
  out('y', () => { try { return JSON.stringify(schema.validateSync(input, { abortEarly: rnd(2) === 1 })); } catch (e) { return e.name + sum(JSON.stringify(e.errors)); } }); }`],
  qs: ['qs', `import qs from 'qs';
const part = () => pick(['a', 'b[c]', 'd[]', 'e[0]', 'f.g', '%20', 'a', 'x[y][z]', '__proto__']) + pick(['=1', '=', '', '=%E2%82%AC', '=a+b', '=1,2']);
for (let i = 0; i < 60; i++) { const s = Array.from({ length: rnd(5) }, part).join('&'); out('q', () => { const o = qs.parse(s, pick([{}, { allowDots: true }, { comma: true }, { depth: 1 }])); return JSON.stringify(o) + qs.stringify(o, pick([{}, { arrayFormat: 'brackets' }, { arrayFormat: 'repeat' }, { allowDots: true }, { encode: false, sort: (a, b) => a.localeCompare(b) }])); }); }`],
  marked: ['marked', `import { marked } from 'marked';
const bits = ['# ', '## ', '**', '_', '\`', '\`\`\`js\\n', '\\n\`\`\`\\n', '- ', '1. ', '> ', '[a](http://x.y "t")', '![i](u)', '|a|b|\\n|-|-|\\n', '<b>', '&amp;', '\\n', '\\n\\n', 'word ', '* ', '~~', '---\\n', '    code\\n', 'http://a.b ', '\\\\*'];
for (let i = 0; i < 40; i++) { const md = Array.from({ length: 2 + rnd(20) }, () => pick(bits)).join(''); out('md', () => sum(marked.parse(md)) + JSON.stringify(marked.lexer(md).map((t) => t.type))); }`],
  lodash: ['lodash-es', `import * as _ from 'lodash-es';
for (let i = 0; i < 20; i++) { const list = Array.from({ length: rnd(12) }, () => ({ k: pick(['a', 'b', 'c']), n: rnd(10), deep: { v: [rnd(3)] } }));
  out('l', () => JSON.stringify([_.groupBy(list, 'k'), _.sortBy(list, ['k', 'n']).map((x) => x.n), _.orderBy(list, ['n'], ['desc']).map((x) => x.k), _.uniqBy(list, 'n').length, _.chunk(list, 3).length, _.sumBy(list, 'n'), _.merge({}, list[0], list[1]), _.isEqual(list[0], _.cloneDeep(list[0])), _.get(list, '[0].deep.v[0]', 'd'), _.set({}, 'a.b[1].c', 1), _.camelCase(word(12)), _.kebabCase(word(12)), _.startCase(word(12)), _.template('<%= a %>-<%- b %>') ? 0 : 1, _.difference([1, 2, 3], [rnd(4)]), _.countBy(list, 'k'), _.flattenDeep([[1, [2, [rnd(5)]]]]), _.debounce ? 1 : 0, _.round(rnd(1000) / 7, 2), _.padStart('x', 5, 'ab'), _.words(word(20))])); }`.replace("_.template('<%= a %>-<%- b %>') ? 0 : 1, ", '')],
  immer: ['immer', `import { produce, enableMapSet, enablePatches, produceWithPatches, applyPatches } from 'immer';
enableMapSet(); enablePatches();
let state = { list: [{ n: 1 }], map: new Map([['a', { v: 1 }]]), set: new Set([1]), deep: { a: { b: 0 } } };
for (let i = 0; i < 60; i++) out('i', () => { const [next, patches, back] = produceWithPatches(state, (d) => { pick([() => d.list.push({ n: rnd(9) }), () => d.list.splice(rnd(3), 1), () => { if (d.list[0]) d.list[0].n++; }, () => d.map.set(word(1), { v: i }), () => d.map.delete('a'), () => d.set.add(rnd(5)), () => d.deep.a.b += 1, () => d.list.sort((a, b) => a.n - b.n), () => { delete d.deep.a; d.deep.a = { b: i }; }, () => {}])(); }); const same = next === state; const undone = applyPatches(next, back); state = next; return same + JSON.stringify([state.list, [...state.map], [...state.set], state.deep, patches, undone.list, Object.isFrozen(state.list)]); });`],
  fuse: ['fuse.js', `import Fuse from 'fuse.js';
const items = Array.from({ length: 40 }, () => ({ title: word(3 + rnd(12), 'abcde '), tags: [word(4, 'xyz'), word(4, 'abc')] }));
const fuse = new Fuse(items, { keys: ['title', 'tags'], includeScore: true, includeMatches: true, threshold: 0.5, ignoreLocation: true, useExtendedSearch: true });
for (let i = 0; i < 30; i++) out('f', () => sum(JSON.stringify(fuse.search(pick(['', "'", '^', '!']) + word(1 + rnd(5), 'abcde'), { limit: 5 }))));`],
  csv: ['papaparse', `import P from 'papaparse';
const cell = () => pick(['a', '1', '-2.5', 'true', '', '"q"', 'x,y', 'l\\nm', ' sp ', '2024-01-01T00:00:00.000Z', '"', ';', '\\t']);
for (let i = 0; i < 40; i++) out('c', () => { const rows = Array.from({ length: 1 + rnd(5) }, () => [cell(), cell(), cell()]); const text = P.unparse(rows, pick([{}, { delimiter: ';' }, { quotes: true }, { newline: '\\n' }])); const back = P.parse(text, pick([{}, { dynamicTyping: true }, { header: true, skipEmptyLines: true }])); return text + JSON.stringify([back.data, back.errors.map((e) => e.code), back.meta.delimiter]) + sum(JSON.stringify(P.parse(word(60, 'ab,";\\n '), { header: rnd(2) === 1 }).data)); });`],
};

fs.mkdirSync(out, { recursive: true });
fs.copyFileSync(new URL('./prelude.js', import.meta.url), path.join(out, 'prelude.js'));
const paths = fs.readdirSync(store).map((d) => path.join(store, d, 'node_modules')).concat(more ? [path.resolve(more)] : []);
for (const [name, [pkg, driver]] of Object.entries(LIBS)) {
  const dir = newest(pkg);
  if (!dir) { console.log(name, 'not installed'); continue; }
  try {
    const built = await esbuild.build({
      stdin: { contents: driver.replace(/^(import .*\n)+/, (m) => m + COMMON), resolveDir: dir, sourcefile: name + '.js' },
      bundle: true, format: 'esm', platform: 'browser', write: false, nodePaths: paths, logLevel: 'silent',
    });
    fs.writeFileSync(path.join(out, `lib-${name}.js`), built.outputFiles[0].text);
  } catch (e) {
    console.log(name, e.errors?.[0]?.text ?? e.message);
  }
}
