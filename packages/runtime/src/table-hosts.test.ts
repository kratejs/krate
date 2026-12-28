import raw from './testdata/table-hosts.json';
import { describe, expect, it } from 'vitest';
import { tableHosts } from './table-hosts.js';

// The compiler's table_hosts.rs runs the same cases.
const cases = raw as [string, string][];

describe('tableHosts', () => {
  it.each(cases)('%s', (html, want) => {
    expect(tableHosts(html)).toBe(want);
    expect(tableHosts(want)).toBe(want);
  });

  it('gives markup a parser leaves in the table', () => {
    const moved = (at: HTMLElement) => [...at.querySelectorAll('table')].some((t) => t.previousElementSibling?.localName.startsWith('krate-'));
    for (const [html] of cases.filter(([a, b]) => a !== b && a.startsWith('<table'))) {
      const at = document.createElement('div');
      at.innerHTML = tableHosts(html);
      expect(moved(at)).toBe(false);
      at.innerHTML = html;
      expect(moved(at)).toBe(true);
    }
  });
});
