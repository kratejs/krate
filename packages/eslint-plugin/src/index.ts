import type { ESLint, Linter } from 'eslint';
import { callSignals } from './call-signals.js';
import { noAsyncEffect } from './no-async-effect.js';
import { noSetInMemo } from './no-set-in-memo.js';
import { noSignalMutation } from './no-signal-mutation.js';

const rules = {
  'call-signals': callSignals,
  'no-async-effect': noAsyncEffect,
  'no-set-in-memo': noSetInMemo,
  'no-signal-mutation': noSignalMutation,
};

const base = { meta: { name: '@krate/eslint-plugin' }, rules } satisfies ESLint.Plugin;

const recommended: Linter.Config = {
  name: '@krate/recommended',
  plugins: { '@krate': base },
  rules: Object.fromEntries(Object.keys(rules).map((name) => [`@krate/${name}`, 'error'])) as Linter.RulesRecord,
};

const plugin: typeof base & { configs: { recommended: Linter.Config } } = { ...base, configs: { recommended } };

export default plugin;
