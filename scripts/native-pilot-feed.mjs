// Exercise the real package updater using only a temporary app signing key
// and a private loopback server. No OS signing identities or release service.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { basename, join } from 'node:path';
import { decodeFrames, encodeFrame } from '../packages/app/dist/wire.js';

async function updater(url) {
  const session = await fetch(url, { redirect: 'manual' });
  const cookie = session.headers.getSetCookie().map(c => c.split(';')[0]).join('; ');
  assert.ok(cookie);
  const origin = new URL(url).origin;
  const headers = { cookie, origin, 'content-type': 'application/x-krate-frames' };
  async function request(path, init) {
    const response = await fetch(origin + path, { headers, signal: AbortSignal.timeout(30_000), ...init });
    assert.equal(response.status, 200);
    return decodeFrames(new Uint8Array(await response.arrayBuffer()));
  }
  async function call(name) {
    const fn = 'krate/updater.' + name;
    const body = encodeFrame({calls: [{id: 1, fn, args: []}]});
    const [frame] = await request('/__krate/call', {method: 'POST', body});
    assert.equal(frame.id, 1);
    assert.ok(!frame.err, JSON.stringify(frame.err));
    return frame;
  }
  async function download() {
    const {stream} = await call('download');
    assert.ok(stream);
    const chunks = await request('/__krate/stream/' + encodeURIComponent(stream));
    const last = chunks.at(-1);
    assert.ok(last.end || last.err, 'no end of update stream');
    return last;
  }
  return {call, download};
}

export async function rehearse({project, fresh, cli, shell, template, key, session, environment, browser, saved, digest}) {
  const mac = process.platform === 'darwin';
  const windows = process.platform === 'win32';
  const format = !mac && !windows ? 'tar.gz' : 'zip';
  const config = join(project, 'krate.config.ts');
  const built = join(project, 'dist-native/packages');
  const home = join(fresh, 'upgrade-home');
  const installed = join(fresh, 'installed');
  const data = join(home, mac ? 'Library/Application Support' : '', 'org.krate.pilotnote');
  const note = join(data, 'note.txt');
  const marker = join(data, 'confirmed.txt');
  const state = join(data, 'updater/state.json');
  const program = join(installed, mac ? 'Pilot Note.app/Contents/MacOS/Pilot Note' : windows ? 'Pilot Note/Pilot Note.exe' : 'pilot-note');
  mkdirSync(installed);
  mkdirSync(data, {recursive:true});
  const env = environment(home);
  const requests = [];
  const otherRequests = [];
  const checks = [];
  let mode = 'interrupted';
  let manifest;
  let binary;
  const transfer = createServer((req, res) => {
    if (req.url === '/feed.json') {
      checks.push(mode);
      if (mode === 'halted') return res.writeHead(204).end();
      return res.writeHead(200, {'Content-Type':'application/json'}).end(manifest);
    }
    if (!binary || req.url !== new URL(JSON.parse(manifest).url).pathname) return res.writeHead(404).end();
    const range = req.headers.range || '';
    const start = Number(/^bytes=(\d+)-$/.exec(range)?.[1] || 0);
    (mode === 'otherSigner' ? otherRequests : requests).push({ mode, start });
    if (mode === 'interrupted') {
      res.writeHead(200, {'Content-Length':binary.length});
      res.write(binary.subarray(0, 131072), () => res.destroy());
    } else if (mode === 'corrupt') {
      const damaged = Buffer.from(binary);
      damaged[damaged.length >> 1] ^= 1;
      res.writeHead(200).end(damaged);
    } else {
      if (start) res.writeHead(206, { 'Content-Length': binary.length - start, 'Content-Range': 'bytes ' + start + '-' + (binary.length-1) + '/' + binary.length });
      res.end(binary.subarray(start));
    }
  });
  transfer.listen(0, '127.0.0.1');
  await once(transfer, 'listening');
  const origin = 'http://127.0.0.1:' + transfer.address().port;
  const opts = { cwd: installed, encoding:'utf8', timeout:120_000, env, stdio:'pipe' };
  const release = (first, signingKey = key, settings = template) => {
    rmSync(built, {recursive:true,force:true});
    // Only the older installer opts into a test feed override. The update
    // has the normal distributed manifest with no debug controls.
    const configText = first ? settings.replace("version: '1.1.0'", "version: '1.0.0', debug: true") : settings;
    writeFileSync(config, configText);
    execFileSync(cli, ['native','build','.', '--release','--renderer','native','--window','cpu','--shell',shell,
      '--package','--format',format,'--update-base-url',origin], {
      ...opts, cwd:project, env:{...env,KRATE_UPDATER_PRIVATE_KEY_FILE:signingKey},
    });
    const file = readdirSync(built).find(f => f.endsWith('.' + format));
    assert.ok(file, 'missing release archive');
    return join(built,file);
  };
  const version = () => execFileSync(program, ['--version'], opts).trim();
  const app = {home, program};
  const devFeed = { KRATE_UPDATER_FEED: origin + '/feed.json', KRATE_UPDATER_ALLOW_HTTP:'1' };
  try {
    const source = release(true);
    if (mac) execFileSync('ditto', ['-x','-k',source,installed],opts);
    else {
      // Prefer the Windows system bsdtar over GNU tar from a Git Bash PATH.
      const tar = windows ? join(process.env.SystemRoot, 'System32', 'tar.exe') : 'tar';
      execFileSync(tar, ['-xf', source, '-C', installed], opts);
    }
    assert.equal(version(), 'Pilot Note 1.0.0');
    const before = digest(program);
    const latest = () => readFileSync(join(built, readdirSync(built).find(f => f.startsWith('latest-') && f.endsWith('.json'))), 'utf8');
    // A complete archive signed by a different test identity must be rejected
    // even though the package and its own feed agree.
    const otherKey = join(fresh, 'second-throwaway.key');
    const generated = execFileSync(cli, ['native', 'keygen', '--key-out', otherKey], opts);
    const publicKey = /publicKey: "([^"]+)"/.exec(generated)?.[1];
    assert.ok(publicKey);
    const otherSettings = template.replace(/publicKey: '[^']+'/, `publicKey: '${publicKey}'`);
    assert.notEqual(otherSettings, template);
    const alternate = release(false, otherKey, otherSettings);
    const otherManifest = latest();
    const otherData = readFileSync(alternate);
    const otherSigner = {archive: digest(alternate), requests: otherRequests};
    const update = release(false);
    const trustedManifest = latest();
    const feed = JSON.parse(trustedManifest);
    assert.equal(feed.version,'1.1.0');
    assert.ok(feed.signature && !feed.critical && !feed.min_version);
    assert.equal(new URL(feed.url).origin,origin);
    assert.equal(decodeURIComponent(basename(new URL(feed.url).pathname)),basename(update));
    const trustedData = readFileSync(update);
    const otherFeed = JSON.parse(otherManifest);
    assert.equal(otherFeed.version, feed.version);
    assert.equal(otherFeed.url, feed.url);
    assert.ok(otherFeed.signature && otherFeed.signature !== feed.signature);
    assert.equal(otherFeed.size, otherData.length);
    const report = { format, previous:before, archive:digest(update), requests, otherSigner };
    assert.notEqual(report.archive, otherSigner.archive);
    // Save in the installed old app before staging anything.
    await session(app, async url => {
      const page = await browser.newPage();
      try {
        await page.goto(url);
        await page.waitForFunction(() => document.getElementById('state')?.textContent === 'Ready');
        await page.locator('#note').fill(saved);
        await page.locator('#save').click();
        await page.waitForFunction(() => document.getElementById('state')?.textContent === 'Saved');
      } finally { await page.close(); }
    });
    assert.equal(readFileSync(note, 'utf8'), saved);
    for (const trial of ['halted', 'otherSigner', 'corrupt', 'interrupted', 'retry']) {
      mode = trial;
      manifest = mode === 'otherSigner' ? otherManifest : trustedManifest;
      binary = mode === 'otherSigner' ? otherData : trustedData;
      await session(app, async url => {
        const {call, download} = await updater(url);
        if (mode === 'halted') {
          // Pause after this very client has seen the signed offer. A fresh
          // check must also clear the in-process pending download.
          mode = 'eligible';
          const eligible = (await call('check')).ok;
          assert.equal(eligible.version, '1.1.0');
          assert.equal(eligible.required, false);
          mode = 'halted';
          assert.equal((await call('check')).ok, null);
          assert.deepEqual(checks, ['eligible', 'halted']);
          const blocked = await download();
          assert.equal(blocked.err?.code, 'no_update');
          assert.equal(requests.length, 0);
          report.halt = { eligible: eligible.version, offered: null, download: blocked.err.code,
            checks: checks.slice(), transfers: requests.length };
          report.halted = true;
          return;
        }
        const offered = (await call('check')).ok;
        assert.equal(offered.version,'1.1.0');
        assert.equal(offered.required,false);
        const result = await download();
        if (mode === 'retry') {
          assert.equal(result.end,true);
          await call('apply');
        } else if (mode === 'otherSigner') {
          assert.deepEqual(otherRequests, [{mode, start:0}]);
          assert.equal(result.err?.code, 'bad_signature');
          otherSigner.rejection = result.err.code;
        } else {
          assert.ok(result.err, 'the failed download completed');
          report[mode] = result.err.code;
          if (mode === 'corrupt') assert.equal(result.err.code, 'bad_signature');
        }
      }, devFeed);
      if (mode !== 'retry') {
        assert.equal(digest(program), before);
        assert.equal(version(), 'Pilot Note 1.0.0');
      }
      assert.equal(readFileSync(note, 'utf8'), saved);
    }
    assert.ok(requests.some(r => r.mode === 'retry' && r.start > 0), 'resume was not attempted');
    assert.equal(version(), 'Pilot Note 1.1.0');
    assert.equal(JSON.parse(readFileSync(state, 'utf8')).phase, 'pending');
    assert.ok(!existsSync(marker));
    const calls = [];
    await session(app, async url => {
      const started = JSON.parse(readFileSync(state, 'utf8'));
      assert.equal(started.phase, 'pending');
      assert.equal(started.starts, 1);
      const page = await browser.newPage();
      page.on('request', req => {
        if (!req.url().endsWith('/__krate/call')) return;
        for (const frame of decodeFrames(req.postDataBuffer())) {
          for (const call of frame.calls) calls.push(call.fn);
        }
      });
      try {
        await page.goto(url);
        await page.waitForFunction(() => document.getElementById('state')?.textContent === 'Ready');
        assert.equal(await page.locator('#note').inputValue(),saved);
        assert.equal(JSON.parse(readFileSync(state,'utf8')).phase, '');
      } finally { await page.close(); }
    });
    assert.deepEqual(calls, [
      'src/lib/note.host.load', 'src/lib/note.host.opened', 'krate/updater.status',
      'krate/updater.markHealthy', 'src/lib/note.host.confirmed',
    ]);
    assert.equal(readFileSync(marker, 'utf8'), '1.1.0');
    report.confirmations = calls.filter(name => name === 'krate/updater.markHealthy').length;
    report.installed = digest(program);
    assert.notEqual(report.installed, before);
    report.notePreserved = readFileSync(note, 'utf8') === saved;
    assert.ok(report.notePreserved);
    report.confirmed = true;
    report.devOnlyFeed = true;
    return report;
  } finally {
    transfer.close();
    transfer.closeAllConnections();
    assert.ok(existsSync(config));
  }
}
