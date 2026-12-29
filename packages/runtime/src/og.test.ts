import { expect, test } from 'vitest';
import { buildImageSpec } from './og.js';

test('ImageResponse retains SVG geometry through a component', () => {
  const logo = () => ({
    type: 'svg', props: { viewBox: '0 0 10 10', width: 20, onClick: () => {} },
    children: [{ type: 'path', props: { d: 'M0 0H6V6Z', strokeWidth: 2 } }],
  });
  const { tree } = buildImageSpec({ type: logo });
  expect(tree.attrs).toEqual({ viewBox: '0 0 10 10', width: 20 });
  expect(tree.children?.[0]?.attrs).toEqual({ d: 'M0 0H6V6Z', strokeWidth: 2 });
});
