import type { Rule } from 'eslint';
import { identifierKind, importedName } from './signals.js';

const FUNCTIONS = new Set(['ArrowFunctionExpression', 'FunctionExpression', 'FunctionDeclaration']);

export const noSetInMemo: Rule.RuleModule = {
  meta: {
    type: 'problem',
    docs: { description: 'disallow setting a signal while computing a memo' },
    schema: [],
    messages: { set: "'{{name}}' sets a signal inside createMemo. A memo must only compute a value; set signals in an event handler or createEffect." },
  },
  create(context) {
    return {
      CallExpression(node) {
        if (identifierKind(context, node.callee) !== 'setter') return;
        let fn: any = node.parent;
        while (fn && !FUNCTIONS.has(fn.type)) fn = fn.parent;
        const call = fn?.parent;
        if (call?.type !== 'CallExpression' || call.arguments[0] !== fn) return;
        if (importedName(context.sourceCode.getScope(call), call.callee) !== 'createMemo') return;
        context.report({ node, messageId: 'set', data: { name: (node.callee as any).name } });
      },
    };
  },
};
