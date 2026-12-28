// @vitest-environment node
import { expect, test } from 'vitest';
import { Portal } from '../src/portal/portal';

test('leaves portal placement to the browser during server rendering', () => {
  expect(Portal({ children: 'Details' })).toBeNull();
});
