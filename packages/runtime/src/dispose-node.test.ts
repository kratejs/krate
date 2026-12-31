import { expect, test } from 'vitest';
import { disposeNode, krateTrackNode } from './dom.js';

const tree = (html: string): HTMLElement => {
  const el = document.createElement('div');
  el.innerHTML = html;
  return el;
};

test('ends what is tied to any node of a tree, once', () => {
  const el = tree('<p>one</p><!--c--><ul><li>two</li></ul>');
  const seen: string[] = [];
  const nodes = [el, el.firstChild!, el.firstChild!.firstChild!, el.childNodes[1], el.querySelector('li')!.firstChild!];
  nodes.forEach((n) => krateTrackNode(n, () => seen.push(n.nodeName + (n.nodeValue ?? ''))));
  disposeNode(el);
  disposeNode(el);
  expect(seen).toEqual(['DIV', 'P', '#textone', '#commentc', '#texttwo']);
});

test('reaches every sibling when a disposer removes the next one', () => {
  const el = tree('<i></i><b></b><u></u><s></s>');
  const seen: string[] = [];
  const [i, b, u, s] = Array.from(el.children);
  krateTrackNode(i, () => b.remove());
  for (const n of [u, s]) krateTrackNode(n, () => seen.push(n.localName));
  disposeNode(el);
  expect(seen).toEqual(['u', 's']);
});

test('leaves what a node hides from its childNodes', () => {
  const el = tree('<p><b></b></p>');
  let ended = 0;
  krateTrackNode(el.querySelector('b')!, () => ended++);
  const p = el.firstChild as HTMLElement;
  Object.defineProperty(p, 'childNodes', { configurable: true, get: () => [] });
  disposeNode(el);
  expect(ended).toBe(0);
  delete (p as { childNodes?: unknown }).childNodes;
  disposeNode(el);
  expect(ended).toBe(1);
});
