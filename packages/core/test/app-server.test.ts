import { expect, test } from 'vitest';
import { readyUrl } from '../src/app-server.js';

test('reads the address of the server, with and without colours', () => {
  expect(readyUrl('  Krate server ready at http://127.0.0.1:40123 (12ms)\n')).toBe('http://127.0.0.1:40123');
  expect(readyUrl('\x1b[1m\x1b[32m  Krate server ready\x1b[0m at http://127.0.0.1:40123 (12ms)\n')).toBe('http://127.0.0.1:40123');
  expect(readyUrl('  Serving /app from http://127.0.0.1:1\n')).toBeUndefined();
});
