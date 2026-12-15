import { afterEach, expect, test } from 'vitest';
import { patchLabels } from './text-patch.js';

afterEach(() => document.body.replaceChildren());
const title = { path: [0], tag: 'h2', key: '', before: 'Hello', after: 'Hi', oldWrap: '', newWrap: 'strong' };
const button = { ...title, path: [1], tag: 'button', key: 'k:2', before: 'Add', after: 'More', newWrap: '' };
test('patches literal labels and safe inline emphasis without replacing controls', () => {
  document.body.innerHTML = '<div id="root"><h2>Hello</h2><button data-k="k:2">Add</button></div>';
  const control = document.querySelector('button')!;
  control.focus();
  expect(patchLabels([title, button])).toBe(true);
  expect(document.activeElement).toBe(control);
  expect(control.textContent).toBe('More');
  expect(document.querySelector('strong')?.textContent).toBe('Hi');
  expect(patchLabels([{ ...title, before: 'Hi', after: '<a>', oldWrap: 'strong', newWrap: '' }])).toBe(true);
  expect(document.querySelector('h2')?.innerHTML).toBe('&lt;a&gt;');
});
test('leaves all targets alone on stale text or unsafe structure', () => {
  document.body.innerHTML = '<div id="root"><h2>Hello</h2><button data-k="k:2">Changed</button></div>';
  expect(patchLabels([title, button])).toBe(false);
  expect(patchLabels([{ ...title, newWrap: 'script' }])).toBe(false);
  expect(document.querySelector('h2')?.innerHTML).toBe('Hello');
});
