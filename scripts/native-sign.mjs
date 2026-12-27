// Hosted QA only. Never import keys into system stores or upload signed packages.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { gpgKey, signtool } from './rust-native-sign.mjs';

const windows = process.platform === 'win32';
assert.equal(process.env.GITHUB_ACTIONS, 'true');
assert.equal(process.env.GITHUB_REF_NAME, windows ? 'qa/native-sign-windows' : 'qa/native-sign-linux');
assert.ok(windows || process.platform === 'linux');
const cli = resolve(process.argv[2], 'bin', windows ? 'krate.exe' : 'krate');
const root = mkdtempSync(join(tmpdir(), 'krate-sign-'));
const project = join(root, 'app');
const env = { ...process.env, HOME: root, USERPROFILE: root, TEMP: root, TMP: root, TMPDIR: root };
for (const key of Object.keys(env)) if (key.toUpperCase().startsWith('KRATE_')) delete env[key];
const digest = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const report = { scope: 'Ephemeral test signer only. No public trust, timestamp or distribution.', checks: [] };

// Keep command output, generated passwords and private files out of CI logs.
function run(program, args, cwd = root, more = {}) {
  const { status, stdout } = spawnSync(program, args, { cwd, env: { ...env, ...more }, encoding: 'utf8', timeout: 180_000 });
  return { ok: status === 0, status, out: stdout ?? '' };
}
function must(program, args, cwd, more) {
  const result = run(program, args, cwd, more);
  if (!result.ok) throw new Error('Failed: ' + program + ' ' + args[0] + ' exit ' + result.status);
  return result.out;
}

function windowsKey() {
  assert.ok(signtool(), 'Windows SDK required');
  const password = randomBytes(24).toString('hex');
  const pfx = join(root, 'test.pfx');
  writeFileSync(join(root, 'test.cnf'), '[req]\ndistinguished_name=dn\nprompt=no\n[dn]\nCN=Krate QA\n');
  must('openssl', ['req', '-config', 'test.cnf', '-x509', '-newkey', 'rsa:3072', '-nodes', '-days', '1',
    '-addext', 'basicConstraints=critical,CA:false', '-addext', 'keyUsage=critical,digitalSignature',
    '-addext', 'extendedKeyUsage=codeSigning', '-keyout', 'test.key', '-out', 'test.crt']);
  must('openssl', ['x509', '-in', 'test.crt', '-outform', 'DER', '-out', 'test.der']);
  must('openssl', ['pkcs12', '-export', '-inkey', 'test.key', '-in', 'test.crt', '-out', pfx,
    '-passout', 'env:QA_PASSWORD'], root, { QA_PASSWORD: password });
  return { KRATE_WINDOWS_PFX: pfx, KRATE_WINDOWS_PFX_PASSWORD: password, KRATE_WINDOWS_TIMESTAMP_URL: 'none' };
}

function verifyWindows(archive) {
  return JSON.parse(must('python', ['-c', `
import hashlib, json, lief, pathlib, sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    [exe] = [name for name in z.namelist() if name.lower().endswith(".exe")]
    data = bytearray(z.read(exe))
binary = lief.PE.parse(bytes(data))
[signature] = binary.signatures
[signer] = signature.signers
flags = lief.PE.Signature.VERIFICATION_FLAGS
if signer.cert.raw != pathlib.Path("test.der").read_bytes() or binary.verify_signature() != flags.OK:
    sys.exit(1)
digest = hashlib.sha256(data).hexdigest()
data[len(data) // 2] ^= 1
if not (lief.PE.parse(bytes(data)).verify_signature() & flags.BAD_DIGEST):
    sys.exit(2)
print(json.dumps(dict(executable_sha256=digest, verification="Authenticode", negative="BAD_DIGEST")))
`, archive]));
}

function verifyLinux(archive, key) {
  const signature = archive + '.asc';
  const verify = file => run('gpg', ['--batch', '--no-auto-key-retrieve', '--status-fd', '1',
    '--verify', signature, file], root, key.env);
  const valid = verify(archive);
  assert.ok(valid.ok && valid.out.includes('[GNUPG:] VALIDSIG ' + key.id + ' '), 'expected this job signer');
  const data = readFileSync(archive);
  data[data.length >> 1] ^= 1;
  const bad = join(root, 'changed');
  writeFileSync(bad, data);
  const invalid = verify(bad);
  assert.ok(!invalid.ok && invalid.out.includes('[GNUPG:] BADSIG '), 'changed package must fail verification');
  return { signature_sha256: digest(signature), verification: 'GPG detached', negative: 'BADSIG' };
}

try {
  cpSync('scripts/fixtures/installed-note', project, { recursive: true });
  for (const name of ['app', 'core', 'runtime']) {
    for (const part of ['dist', 'package.json']) {
      cpSync(join('release-src/packages', name, part), join(project, 'node_modules/@krate', name, part), { recursive: true });
    }
  }
  report.complete = false;
  const key = windows ? null : gpgKey(run, root);
  const signing = windows ? windowsKey() : { ...key.env, KRATE_GPG_KEY: key.id };
  const formats = windows ? ['zip'] : ['tar.gz', 'deb'];
  for (const renderer of ['native', 'webview']) {
    const out = join(root, renderer);
    const options = renderer === 'native' ? ['--window', 'cpu'] : [];
    console.log('Building', renderer);
    must(cli, ['native', 'build', '.', '--release', '--package', '--sign', '--format', formats.join(','),
      '--renderer', renderer, '--out', out, ...options], project, signing);
    for (const format of formats) {
      const files = readdirSync(out, { recursive: true }).filter(name => name.endsWith('.' + format));
      assert.equal(files.length, 1);
      const archive = join(out, files[0]);
      const row = { renderer, format, archive_sha256: digest(archive), passed: false };
      report.checks.push(row);
      Object.assign(row, windows ? verifyWindows(archive) : verifyLinux(archive, key));
      row.passed = true;
      console.log(renderer, format, row.verification, 'verified and changed copy rejected');
    }
  }
  report.complete = true;
} finally {
  if (!windows) run('gpgconf', ['--kill', 'gpg-agent'], root, { GNUPGHOME: join(root, 'gnupg') });
  rmSync(root, { recursive: true, force: true, maxRetries: 5 });
  writeFileSync('evidence/signatures.json', JSON.stringify(report, null, 2) + '\n');
}
