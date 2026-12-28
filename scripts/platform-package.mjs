/**
 * Shared description of the per-platform binary packages (@krate/core-<platform>).
 * Used by build-platform-packages.mjs to generate them and by check-release.mjs
 * to prove the generated manifest stays publishable.
 */

export const repo = {
  url: 'https://github.com/kratejs/krate.git',
  homepage: 'https://github.com/kratejs/krate',
  bugs: 'https://github.com/kratejs/krate/issues',
};

export const platforms = [
  { pkg: 'core-win32-x64', os: 'win32', cpu: 'x64', rust: 'x86_64-pc-windows-msvc', ext: '.exe' },
  { pkg: 'core-win32-arm64', os: 'win32', cpu: 'arm64', rust: 'aarch64-pc-windows-msvc', ext: '.exe' },
  { pkg: 'core-linux-x64', os: 'linux', cpu: 'x64', rust: 'x86_64-unknown-linux-gnu', ext: '' },
  { pkg: 'core-linux-x64-musl', os: 'linux', cpu: 'x64', rust: 'x86_64-unknown-linux-musl', ext: '', musl: true },
  { pkg: 'core-linux-arm64', os: 'linux', cpu: 'arm64', rust: 'aarch64-unknown-linux-gnu', ext: '' },
  { pkg: 'core-darwin-x64', os: 'darwin', cpu: 'x64', rust: 'x86_64-apple-darwin', ext: '' },
  { pkg: 'core-darwin-arm64', os: 'darwin', cpu: 'arm64', rust: 'aarch64-apple-darwin', ext: '' },
];

/**
 * The shells of Krate Native, by the cargo features each is built with. A
 * release of an app takes the smallest one that has what the app needs; the
 * names are those of `Parts` in crates/krate-native/src/app/shell.rs.
 */
export const shells = [
  { name: 'krate-shell', features: ['webview', 'typescript', 'sqlite'] },
  { name: 'krate-shell-ts', features: ['webview', 'typescript'] },
  { name: 'krate-shell-db', features: ['webview', 'sqlite'] },
  { name: 'krate-shell-lean', features: ['webview'] },
];

/** The shell with the native renderer, which shows pages without a webview. */
export const nativeShell = 'krate-shell-native';

/** The programs that every platform package has, without their ending. */
export const programs = ['krate', ...shells.map((s) => s.name), nativeShell];

/**
 * The package.json of one platform package.
 *
 * It must not declare `bin`. Every platform package is an optional dependency
 * of @krate/core, and on any machine most of them do not match os/cpu/libc.
 * npm 10 rolls those back as failed optional dependencies, and the rollback
 * removes the bin link they would have created. That link is
 * node_modules/.bin/krate, the same path @krate/core links its own bin to, so
 * the install ends with no krate command at all. @krate/core finds the binary
 * by path (<pkg>/bin/krate), so nothing needs the link.
 *
 * Without `bin`, the binaries need publishConfig.executableFiles: pnpm packs every
 * other file as 0644 whatever its mode on disk, and a binary with no exec bit
 * fails with EACCES on every install outside Windows.
 *
 * The package holds the compiler and its shells side by side. The compiler
 * finds a shell by looking next to its own executable, so all stay in bin/.
 */
export function platformManifest(target, version) {
  return {
    name: `@krate/${target.pkg}`,
    version,
    description: `The Krate compiler binary and the Krate Native shells (krate-shell) for ${target.os} ${target.cpu}${target.musl ? ' (musl)' : ''}.`,
    license: 'Apache-2.0',
    os: [target.os],
    cpu: [target.cpu],
    homepage: repo.homepage,
    repository: { type: 'git', url: repo.url },
    bugs: { url: repo.bugs },
    keywords: ['krate', 'ssg', 'compiler', target.os, target.cpu],
    files: ['bin', 'NOTICE'],
    publishConfig: { executableFiles: programs.map((name) => `./bin/${name}${target.ext}`) },
  };
}

/**
 * The NOTICE file a Krate npm package ships. Apache-2.0 section 4(d) makes
 * redistributions, forks included, keep it, so the credit to Krate travels
 * with every copy of the package.
 */
export function packageNotice(name) {
  return `${name}
Copyright 2026 The Krate Authors

This package is part of Krate (https://github.com/kratejs/krate,
https://krate.js.org), licensed under the Apache License, Version 2.0
(https://www.apache.org/licenses/LICENSE-2.0).

Under section 4(d) of the License, any redistribution of this package or of
a Derivative Work, including a fork, must retain this NOTICE file, or the
attribution notices it contains.
`;
}

/** The part of the root's NOTICE about data inside the krate program. */
export function dataNotice(notice) {
  const at = notice.indexOf('The krate program contains data of');
  if (at === -1) throw new Error('NOTICE does not name the data in the krate program');
  return '\n' + notice.slice(at);
}
