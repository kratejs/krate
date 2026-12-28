import type { Rule } from 'eslint';
import { readCall, unwrap } from './signals.js';

const MUTATORS = new Set(['push', 'pop', 'shift', 'unshift', 'splice', 'sort', 'reverse', 'fill', 'copyWithin']);

function root(node: any): any {
  let at = unwrap(node);
  while (at?.type === 'MemberExpression') at = unwrap(at.object);
  return at;
}

export const noSignalMutation: Rule.RuleModule = {
  meta: {
    type: 'problem',
    docs: { description: 'disallow changing the value of a signal in place, which updates nothing on the page' },
    schema: [],
    messages: { mutate: "This changes the value of '{{name}}' in place, so nothing that reads it updates. Pass a new value to its setter." },
  },
  create(context) {
    const report = (node: any, target: any) => {
      if (unwrap(target)?.type !== 'MemberExpression') return;
      const name = readCall(context, root(target));
      if (name) context.report({ node, messageId: 'mutate', data: { name } });
    };
    return {
      CallExpression(node) {
        const callee = unwrap(node.callee);
        if (callee?.type !== 'MemberExpression' || callee.computed || !MUTATORS.has(callee.property.name)) return;
        report(node, callee);
      },
      AssignmentExpression: (node) => report(node, node.left),
      UpdateExpression: (node) => report(node, node.argument),
      UnaryExpression(node) {
        if (node.operator === 'delete') report(node, node.argument);
      },
    };
  },
};
