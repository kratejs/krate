import { accessSync, chmodSync, constants, existsSync, readFileSync, statSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { constants as osConstants } from 'node:os';
import { createRequire } from 'node:module';

const __dirname = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
const BIN_DIR = join(__dirname, '..', 'bin');

function binaryName(): string {
  return process.platform === 'win32' ? 'krate.exe' : 'krate';
}

function isMusl(): boolean {
  try {
    const report = (process as unknown as { report?: { excludeNetwork?: boolean; getReport?: () => { header?: { glibcVersionRuntime?: string } } } }).report;
    // A report resolves the names of open sockets unless told not to.
    if (report) report.excludeNetwork = true;
    const header = report?.getReport?.().header;
    return !!header && !header.glibcVersionRuntime;
  } catch {
    return false;
  }
}

function platformPackage(): string {
  const platform = process.platform;
  const arch = process.arch;
  if (platform === 'linux' && arch === 'x64' && isMusl()) {
    return '@krate/core-linux-x64-musl';
  }
  return `@krate/core-${platform}-${arch}`;
}

// A copy of this package under node_modules came from a registry, so only a
// source checkout (or a linked one, which resolves to its real path) can hold a
// binary built on purpose in bin/.
export function isInstalledPackage(dir: string): boolean {
  return dir.split(/[\\/]/).includes('node_modules');
}

export interface LocatedBinary {
  path: string;
  /** The version of the platform package it came from; unset for any other binary. */
  packageVersion?: string;
}

export function locateBinary(binDir: string = BIN_DIR, resolvePackage: (id: string) => string = require.resolve): LocatedBinary {
  // Explicit override for tests and custom deployments.
  const override = process.env.KRATE_BINARY;
  if (override && existsSync(override)) return { path: override };

  const local = join(binDir, binaryName());

  // A binary built from source wins over a platform package that happens to be
  // installed from the registry, which would be an older compiler.
  if (!isInstalledPackage(binDir) && existsSync(local)) return { path: local };

  const pkgName = platformPackage();
  try {
    const manifest = resolvePackage(`${pkgName}/package.json`);
    const binary = join(dirname(manifest), 'bin', binaryName());
    if (existsSync(binary)) return { path: binary, packageVersion: manifestVersion(manifest) };
  } catch {
    // Ignore, try local path
  }

  if (existsSync(local)) return { path: local };

  const pathBin = binaryName();
  if (existsSync(pathBin)) return { path: pathBin };

  return { path: local };
}

function manifestVersion(path: string): string | undefined {
  try {
    const { version } = JSON.parse(readFileSync(path, 'utf-8')) as { version?: unknown };
    return typeof version === 'string' ? version : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Compare a compiler's version, or the output of `krate version` ("krate v0.1.0"),
 * with the npm package version. Returns a warning when they differ, or null when they match or the
 * binary is an unversioned local build ("krate vdev").
 */
export function versionMismatchWarning(binaryOutput: string, packageVersion: string): string | null {
  const m = /v?(\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?)/.exec(binaryOutput);
  if (!m) return null;
  if (m[1] === packageVersion) return null;
  return (
    `warning: the krate binary is v${m[1]} but @krate/core is v${packageVersion}. ` +
    'Reinstall the matching platform package, or point KRATE_BINARY at the right binary.'
  );
}

/**
 * The dist-tag `krate init` asks npm for: the first pre-release identifier of
 * this package's version (0.5.0-beta.3 -> beta), as scripts/release-tag.mjs
 * publishes it, and latest for a stable version.
 */
export function scaffoldTag(packageVersion: string): string {
  const m = /^\d+\.\d+\.\d+-([A-Za-z][A-Za-z0-9-]*)/.exec(packageVersion);
  return m ? m[1] : 'latest';
}

let versionChecked = false;

// A platform package is released with the version of the compiler in it, so its
// manifest answers without starting the compiler a second time. Only a binary
// from elsewhere (KRATE_BINARY, a source build) has to be asked.
function warnOnVersionMismatch(bin: LocatedBinary, packageVersion: string): void {
  if (versionChecked) return;
  versionChecked = true;
  if (bin.packageVersion !== undefined) {
    const warning = versionMismatchWarning(bin.packageVersion, packageVersion);
    if (warning) console.error(warning);
    return;
  }
  try {
    const res = spawnSync(bin.path, ['version'], { encoding: 'utf-8', timeout: 5000 });
    if (res.status !== 0 || typeof res.stdout !== 'string') return;
    const warning = versionMismatchWarning(res.stdout, packageVersion);
    if (warning) console.error(warning);
  } catch {
    // The real invocation below reports an unusable binary.
  }
}

/**
 * Restore the exec bit on an installed compiler. A tarball, mirror or Docker
 * layer can lose it, and that should not stop the CLI. Only binaries under
 * node_modules are touched: a KRATE_BINARY or a source build is the user's own.
 */
export function ensureExecutable(bin: string, platform: NodeJS.Platform = process.platform): void {
  if (platform === 'win32' || !isInstalledPackage(bin)) return;
  try {
    accessSync(bin, constants.X_OK);
    return;
  } catch {
    // Not executable, or missing, which spawn reports.
  }
  try {
    chmodSync(bin, statSync(bin).mode | 0o111);
  } catch {
    // Someone else owns the file. spawn fails next, with a hint.
  }
}

/** The error for a compiler that could not be started, with the way out. */
export function spawnFailure(err: NodeJS.ErrnoException, bin: string, pkg: string = platformPackage()): string {
  const message = `Failed to run krate binary: ${err.message}`;
  if (err.code === 'EACCES') {
    return `${message}\n  hint: the binary is not executable and krate could not fix it. Run \`chmod +x ${bin}\`, reinstall as the user who owns node_modules, or check that the volume is not mounted noexec.`;
  }
  if (err.code === 'ENOENT') {
    return `${message}\n  hint: ${pkg} is not installed. Reinstall without --no-optional or --omit=optional, or set KRATE_BINARY to a compiler you built.`;
  }
  return message;
}

/** Signals the wrapper passes on to the native compiler. */
export const FORWARDED_SIGNALS: readonly NodeJS.Signals[] = ['SIGINT', 'SIGTERM', 'SIGHUP'];

/**
 * Pass SIGINT/SIGTERM/SIGHUP sent to the wrapper on to the compiler, so `kill`
 * on the wrapper pid stops `krate start`/`dev` and its sidecars instead of
 * orphaning them on the port. While a handler is installed the wrapper stays
 * alive until the child exits and then reports its status.
 *
 * On Windows ChildProcess.kill terminates the process outright, which would
 * skip the compiler's graceful shutdown. There the console delivers Ctrl+C to
 * the child itself, so the handlers only keep the wrapper waiting for it.
 * Returns a function that removes the handlers.
 */
export function forwardSignals(
  child: Pick<ChildProcess, 'kill' | 'exitCode' | 'signalCode'>,
  platform: NodeJS.Platform = process.platform,
  target: Pick<NodeJS.EventEmitter, 'on' | 'removeListener'> = process,
): () => void {
  const installed = FORWARDED_SIGNALS.map((sig) => {
    const handler = () => {
      if (platform === 'win32' || child.exitCode !== null || child.signalCode !== null) return;
      try {
        child.kill(sig);
      } catch {
        // Already gone.
      }
    };
    target.on(sig, handler);
    return [sig, handler] as const;
  });
  return () => {
    for (const [sig, handler] of installed) target.removeListener(sig, handler);
  };
}

/** The shell-style exit code for a child that died from a signal (SIGTERM -> 143). */
export function signalExitCode(signal: NodeJS.Signals): number {
  const n = (osConstants.signals as Record<string, number | undefined>)[signal];
  return n ? 128 + n : 1;
}

export type ExitError = Error & { exitCode?: number; signal?: NodeJS.Signals };

/**
 * Exit the wrapper the way the compiler exited. A child killed by a signal is
 * re-raised on the wrapper (handlers are gone by now), so the caller's shell or
 * supervisor sees the same signal, with 128+n as the fallback code.
 */
export function exitLikeChild(err: ExitError): never {
  if (err.signal && process.platform !== 'win32') {
    try {
      process.kill(process.pid, err.signal);
    } catch {
      // Fall through to the numeric code.
    }
  }
  process.exit(err.exitCode || 1);
}

export function execBinary(args: string[], cwd?: string, packageVersion?: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const located = locateBinary();
    const bin = located.path;
    ensureExecutable(bin);
    if (packageVersion) warnOnVersionMismatch(located, packageVersion);
    const proc = spawn(bin, args, {
      stdio: 'inherit',
      cwd: cwd || process.cwd(),
    });
    const unforward = forwardSignals(proc);
    proc.on('close', (code, signal) => {
      unforward();
      if (code === 0) resolve();
      else if (signal) {
        const err: ExitError = new Error(`krate was stopped by ${signal}`);
        err.signal = signal;
        err.exitCode = signalExitCode(signal);
        reject(err);
      } else {
        const err: ExitError = new Error(`krate exited with code ${code}`);
        err.exitCode = code ?? 1;
        reject(err);
      }
    });
    proc.on('error', (err) => {
      unforward();
      reject(new Error(spawnFailure(err, bin)));
    });
  });
}

/**
 * `krate version` reports the native binary, the code that actually runs. The
 * npm wrapper's version can differ from it, so printing that instead would hide
 * a stale platform package. Exec failures surface as a rejection.
 */
export async function printVersion(
  args: string[],
  packageVersion: string,
  run: typeof execBinary = execBinary,
): Promise<void> {
  try {
    await run(args, undefined, packageVersion);
  } catch (err) {
    throw new Error(
      `cannot read the krate binary version (@krate/core is v${packageVersion}): ${(err as Error).message}`,
    );
  }
}
