// Copy only complete, verified results into the site. No network requests.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pkgRoot } from './lib/exec.mjs';

const read = file => JSON.parse(readFileSync(join(pkgRoot, file), 'utf8'));
const mobile = read('results/counter-load.json');
const scene = read('3d/results.json');
const { config, machine, variants } = scene;
const rows = [];
for (const [key, name] of Object.entries({ filament: 'Filament', 'three-compiled': 'three.js compiled', 'three-runtime': 'three.js runtime' })) {
  for (const mode of ['static', 'animated']) {
    const page = variants[key].pages[mode];
    const { startup, frame, memory } = page.median;
    if (variants[key].build?.canvasFallbackWarning || page.errors.length || page.runErrors.length ||
        page.runs.length !== config.runs || !page.glRenderer.includes('SwiftShader') ||
        !page.runs.every(r => r.frame.engineFrames > 0) || !page.counts.drawCallsPerFrame) {
      throw new Error('Check renderer, frames and browser errors for ' + key + ' ' + mode);
    }
    rows.push({ name, scene: mode, firstFrameMs: startup.firstFrameMs, fps: frame.fps, scriptMs: frame.scriptMsPerFrame, heap: memory.jsHeapUsedMB });
  }
}
const graphics = {
  os: machine.os + ' ' + machine.kernel, cpu: machine.cpu, commit: machine.gitSha,
  chromium: machine.chromiumVersion, runs: config.runs, warmup: config.warmupFrames,
  frames: config.measuredFrames, wasm: variants.filament.pages.animated.median.memory.wasmMemoryMB, rows,
};
const results = mobile.apps[0].pages[0].results;
for (const target of ['krate', 'nextjs']) {
  const load = results[target]['lighthouse-mobile'];
  if (!load.fcpMs || !load.lcpMs || !load.fullyLoadedMs || !load.jsRequests) throw new Error('Incomplete load for ' + target);
}
writeFileSync(join(pkgRoot, '../web/src/data/browser-benchmarks.json'), JSON.stringify({ mobile, graphics }, null, 2) + '\n');
