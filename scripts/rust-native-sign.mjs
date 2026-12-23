/**
 * Certificates that live as long as a job, for rust-native-smoke.mjs: the tools
 * of each system sign with them as they would with real ones, and no other
 * machine trusts them.
 */
import { existsSync, mkdirSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const password = () => `krate-ci-${Math.random().toString(36).slice(2)}`;

function must(run, program, args, env) {
  const r = run(program, args, undefined, env);
  if (!r.ok) throw new Error(`${program} ${args[0]}: ${r.out}`);
  return r.out;
}

/** A key of GnuPG in a home of its own. */
export function gpgKey(run, dir) {
  const env = { GNUPGHOME: join(dir, 'gnupg') };
  mkdirSync(env.GNUPGHOME, { mode: 0o700 });
  const batch = join(dir, 'gpg.txt');
  writeFileSync(batch, '%no-protection\nKey-Type: RSA\nKey-Length: 3072\nName-Real: Krate CI\nName-Email: ci@krate.invalid\nExpire-Date: 1d\n%commit\n');
  must(run, 'gpg', ['--batch', '--gen-key', batch], env);
  const keys = must(run, 'gpg', ['--batch', '--list-secret-keys', '--with-colons'], env);
  return { env, id: /^fpr:+([0-9A-F]{40}):/m.exec(keys)[1] };
}

/** An identity of codesign in a keychain of its own. */
export function macIdentity(run, dir) {
  const secret = password();
  const at = (name) => join(dir, name);
  writeFileSync(at('openssl.cnf'), '[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=Krate CI Signing\n[ext]\nbasicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=critical,codeSigning\n');
  // That of the system writes what `security import` reads; newer ones do not.
  const openssl = '/usr/bin/openssl';
  must(run, openssl, ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-config', at('openssl.cnf'), '-keyout', at('ci.key'), '-out', at('ci.crt')]);
  must(run, openssl, ['pkcs12', '-export', '-inkey', at('ci.key'), '-in', at('ci.crt'), '-out', at('ci.p12'), '-passout', `pass:${secret}`]);
  const chain = at('ci.keychain-db');
  const list = must(run, 'security', ['list-keychains', '-d', 'user']);
  const before = list.split('\n').map((l) => l.trim().replaceAll('"', '')).filter(Boolean);
  must(run, 'security', ['create-keychain', '-p', secret, chain]);
  must(run, 'security', ['set-keychain-settings', '-lut', '3600', chain]);
  must(run, 'security', ['unlock-keychain', '-p', secret, chain]);
  must(run, 'security', ['import', at('ci.p12'), '-k', chain, '-P', secret, '-T', '/usr/bin/codesign', '-T', '/usr/bin/security']);
  must(run, 'security', ['set-key-partition-list', '-S', 'apple-tool:,apple:,codesign:', '-s', '-k', secret, chain]);
  must(run, 'security', ['list-keychains', '-d', 'user', '-s', chain, ...before]);
  // Trusting it would open a dialog that nobody answers. codesign does not ask
  // for trust.
  const found = must(run, 'security', ['find-identity', '-p', 'codesigning', chain]);
  return {
    id: /([0-9A-F]{40})\s+"Krate CI Signing"/.exec(found)[1],
    end() {
      run('security', ['list-keychains', '-d', 'user', '-s', ...before]);
      run('security', ['delete-keychain', chain]);
    },
  };
}

/** A certificate for Authenticode that this machine trusts, for CI only. */
export function windowsCertificate(run, dir, subject) {
  const secret = password();
  const quoted = (path) => `'${path.replaceAll("'", "''")}'`;
  const [pfx, cer] = [join(dir, 'ci.pfx'), join(dir, 'ci.cer')];
  const script = [
    "$ErrorActionPreference = 'Stop'",
    `$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject '${subject}' -CertStoreLocation Cert:\\CurrentUser\\My -KeyExportPolicy Exportable -KeySpec Signature -NotAfter (Get-Date).AddDays(3)`,
    `$pw = ConvertTo-SecureString -String '${secret}' -AsPlainText -Force`,
    `Export-PfxCertificate -Cert $cert -FilePath ${quoted(pfx)} -Password $pw | Out-Null`,
    `Export-Certificate -Cert $cert -FilePath ${quoted(cer)} | Out-Null`,
    `Import-Certificate -FilePath ${quoted(cer)} -CertStoreLocation Cert:\\LocalMachine\\Root | Out-Null`,
    `Import-Certificate -FilePath ${quoted(cer)} -CertStoreLocation Cert:\\LocalMachine\\TrustedPeople | Out-Null`,
  ];
  must(run, 'powershell', ['-NoProfile', '-NonInteractive', '-Command', script.join('; ')]);
  return { KRATE_WINDOWS_PFX: pfx, KRATE_WINDOWS_PFX_PASSWORD: secret };
}

/** signtool, which the SDK of Windows does not put on PATH. */
export function signtool() {
  const root = join(process.env['ProgramFiles(x86)'] ?? '', 'Windows Kits', '10', 'bin');
  const arch = process.arch === 'arm64' ? 'arm64' : 'x64';
  const versions = existsSync(root) ? readdirSync(root).sort().reverse() : [];
  return versions.map((v) => join(root, v, arch, 'signtool.exe')).find((p) => existsSync(p));
}
