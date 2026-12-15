// Renders benchmark results as Markdown (and keeps the raw JSON alongside).
import { mkdirp, writeJson } from './exec.mjs';

export function formatBytes(n) {
  if (n == null) return '-';
  const units = ['B', 'KB', 'MB', 'GB'];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}

export function formatMs(n) {
  if (n == null) return '-';
  if (n < 1000) return `${Math.round(n)} ms`;
  return `${(n / 1000).toFixed(2)} s`;
}

export function median(values) {
  if (!values.length) return 0;
  const s = [...values].sort((a, b) => a - b);
  const mid = Math.floor(s.length / 2);
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}

export function renderMarkdown(results) {
  const lines = [];
  lines.push('# Krate Benchmarks');
  lines.push('');
  lines.push(
    `_Generated ${results.meta.date} - Node ${results.meta.node} - Go ${results.meta.go} - ` +
      `${results.meta.os} ${results.meta.arch} - ${results.meta.cpus} CPU(s)_`,
  );
  lines.push('');

  if (results.build?.length) {
    lines.push('## Build time (cold, lower is better)');
    lines.push('');
    lines.push('A single page with a reactive counter and a 100-item list.');
    lines.push('');
    lines.push('| Framework | Version | Median | Best | Output size | JS loaded by the page (gzip) | Emitted client JS (gzip, everything) |');
    lines.push('|-----------|---------|-------:|-----:|------------:|-----------------------------:|-------------------------------------:|');
    for (const row of results.build) {
      lines.push(
        `| ${row.name} | ${row.version ?? '-'} | ${formatMs(row.medianMs)} | ${formatMs(row.bestMs)} | ${formatBytes(row.outputBytes)} | ${formatBytes(row.pageJsGzipBytes)} | ${formatBytes(row.clientJsGzipBytes)} |`,
      );
    }
    lines.push('');
  }

  if (results.api?.length) {
    lines.push('## API throughput (higher is better)');
    lines.push('');
    lines.push(
      '`GET /api/json` -> `{"message":"hello","id":42}` - ' +
        `${results.apiMeta?.connections ?? 32} connections - ${Math.round((results.apiMeta?.durationMs ?? 5000) / 1000)}s`,
    );
    lines.push('');
    lines.push('| Framework | Requests/s | p50 | p99 | Errors |');
    lines.push('|-----------|-----------:|----:|----:|-------:|');
    for (const row of results.api) {
      lines.push(
        `| ${row.name} | ${row.rps.toLocaleString()} | ${row.p50} ms | ${row.p99} ms | ${row.errors} |`,
      );
    }
    lines.push('');
  }

  if (results.ssr?.length) {
    const levels =
      results.ssrMeta?.connectionsList?.length
        ? results.ssrMeta.connectionsList
        : [...new Set(results.ssr.map((r) => r.connections).filter(Boolean))];
    lines.push('## SSR page throughput (higher is better)');
    lines.push('');
    lines.push(
      'A streaming page whose only dynamic content is one runtime-tier component, served by ' +
        '`krate serve` - requests/sec - ' +
        `${Math.round((results.ssrMeta?.durationMs ?? 5000) / 1000)}s per level`,
    );
    lines.push('');
    const targets = [];
    const byId = new Map();
    for (const r of results.ssr) {
      if (!byId.has(r.id)) {
        byId.set(r.id, { name: r.name, impl: r.impl, sidecar: r.sidecar, levels: new Map() });
        targets.push(r.id);
      }
      byId.get(r.id).levels.set(r.connections, r);
    }
    lines.push(`| Target | Renderer | ${levels.map((l) => `${l} conn`).join(' | ')} |`);
    lines.push(`|--------|----------|${levels.map(() => '--------:').join('|')}|`);
    for (const id of targets) {
      const t = byId.get(id);
      const renderer = t.impl === 'go' ? 'Go host' : `${t.sidecar ?? 'node'} SSR`;
      const cells = levels.map((l) => {
        const r = t.levels.get(l);
        return r ? r.rps.toLocaleString() : '-';
      });
      lines.push(`| ${t.name} | ${renderer} | ${cells.join(' | ')} |`);
    }
    lines.push('');
  }

  lines.push('## Methodology');
  lines.push('');
  lines.push(
    '- **Build**: dependencies are installed once, then a cold production build is run ' +
      `${results.buildMeta?.runs ?? 1} time(s); the median is reported. Output size is the ` +
      'total size of the emitted directory. "JS loaded by the page" is the gzip (level 9) size of the ' +
      'JavaScript responses a cold load of the page requests in headless Chromium (cache off, served ' +
      'locally; the counter is clicked afterwards only to confirm it hydrated). "Emitted client JS" is ' +
      'the gzip size of every JavaScript file the build wrote for the browser (Krate: dist without ' +
      'dist/.krate; Next.js: .next/static; Remix: build/client), including chunks this page never requests.',
  );
  lines.push(
    '- **API**: each server is built, warmed up, then load-tested with a fixed ' +
      'concurrency of keep-alive connections for a fixed window; requests per second and ' +
      'latency percentiles are measured. The load generator runs ' +
      `${results.apiMeta?.clientWorkers ?? 1} client worker thread(s) (autocannon; the built-in ` +
      'fallback client is single-process).',
  );
  lines.push(
    '- **SSR**: a streaming page rendering one runtime-tier component is warmed up, then ' +
      'load-tested the same way. TSX components render on the Node SSR sidecar (node vs bun); ' +
      'Go components render on the compiled Go host with no Node renderer in the path.',
  );
  const la = results.meta?.loadAverageStart;
  if (la != null) {
    lines.push(`- Machine load average (1 minute) at start: ${la}; at end: ${results.meta.loadAverageEnd ?? '-'}.`);
  }
  lines.push('- Hardware and toolchain versions are captured in the raw JSON output.');
  lines.push('');
  lines.push('Run it yourself: `pnpm --filter @krate/benchmark bench` (see `packages/benchmark/README.md`).');
  lines.push('');

  return lines.join('\n');
}

export async function writeResults(results, outDir) {
  await mkdirp(outDir);
  await writeJson(`${outDir}/latest.json`, results);
  const md = renderMarkdown(results);
  const { writeFile } = await import('node:fs/promises');
  await writeFile(`${outDir}/latest.md`, md);
  return { markdown: md, json: results };
}
