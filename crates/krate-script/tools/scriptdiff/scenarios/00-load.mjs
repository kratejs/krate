// Every page of the examples site loads, hydrates and comes to rest.
import fs from 'node:fs';
import path from 'node:path';

function pages(root, dir = '') {
  const out = [];
  for (const entry of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
    const rel = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!['_krate', 'chunks', 'assets', 'pagefind'].includes(entry.name)) out.push(...pages(root, rel));
    } else if (entry.name.endsWith('.html')) out.push(rel);
  }
  return out;
}

export default function loadScenarios(sites) {
  if (!sites.examples) return [];
  return pages(sites.examples)
    .sort()
    .map((page) => ({ name: `load examples/${page.replace(/\/?index\.html$/, '') || 'index'}`, site: 'examples', page, steps: [] }));
}
