import type { Rule } from 'eslint';
import { importedName } from './signals.js';

const EFFECTS = new Set(['createEffect', 'createMemo']);

export const noAsyncEffect: Rule.RuleModule = {
  meta: {
    type: 'problem',
    docs: { description: 'disallow async functions in createEffect and createMemo' },
    schema: [],
    messages: {
      async: "'{{name}}' only tracks signals read before the first await. Read them first and start the async work in an inner function, or use createResource.",
    },
  },
  create(context) {
    return {
      CallExpression(node) {
        const name = importedName(context.sourceCode.getScope(node), node.callee);
        const fn = node.arguments[0];
        if (!name || !EFFECTS.has(name) || !fn) return;
        if ((fn.type === 'ArrowFunctionExpression' || fn.type === 'FunctionExpression') && fn.async) {
          context.report({ node: fn, messageId: 'async', data: { name } });
        }
      },
    };
  },
};
