import { expect, test } from 'vitest';
import { nodeVersionError } from '../src/node-version.js';

test('names the required Node version', () => {
  expect(nodeVersionError('20.0.0')).toBeNull();
  expect(nodeVersionError('26.1.0')).toBeNull();
  expect(nodeVersionError('18.19.1')).toContain('Node.js 20 or later is required, and this is Node.js 18.19.1');
});
