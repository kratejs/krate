import { expect, test } from 'vitest';
import { defineConfig, type NativeConfig } from '../src/config.js';

test('accepts the application-confirmed updater and its explicit permission', () => {
  const updater = {
    url: 'https://updates.invalid/{channel}/{target}.json',
    publicKey: 'test',
    confirm: 'app',
    channel: 'beta',
    maxStarts: 1,
    healthTimeout: 60,
  } satisfies NativeConfig['updater'];
  const config = defineConfig({ native: { permissions: ['updater'], updater } });
  expect(config.native?.updater).toEqual(updater);
  // @ts-expect-error The shell rejects unknown confirmation policies.
  void ({ ...updater, confirm: 'always' } satisfies NativeConfig['updater']);
});
