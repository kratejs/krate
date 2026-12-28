import type { Rule } from 'eslint';
import { identifierKind } from './signals.js';

const FUNCTION_MEMBERS = new Set(['call', 'apply', 'bind']);
const RESOURCE_MEMBERS = new Set([...FUNCTION_MEMBERS, 'loading', 'error', 'state']);
const TESTS = new Set(['IfStatement', 'ConditionalExpression', 'WhileStatement', 'DoWhileStatement', 'ForStatement']);

function usedAsValue(node: any, resource: boolean): boolean {
  let child = node;
  let parent = node.parent;
  while (parent && (parent.type === 'TSNonNullExpression' || parent.type === 'TSAsExpression' || parent.type === 'ChainExpression')) {
    child = parent;
    parent = parent.parent;
  }
  if (!parent) return false;
  switch (parent.type) {
    case 'BinaryExpression':
      return !['===', '!==', '==', '!=', 'instanceof'].includes(parent.operator) || [parent.left, parent.right].some((side: any) => side !== child && side.type === 'Literal' && side.value !== null);
    case 'LogicalExpression':
      return parent.left === child;
    case 'UnaryExpression':
      return parent.operator !== 'typeof' && parent.operator !== 'void';
    case 'TemplateLiteral':
      return true;
    case 'SwitchStatement':
      return parent.discriminant === child;
    case 'SpreadElement':
      return parent.argument === child;
    case 'ForOfStatement':
      return parent.right === child;
    case 'MemberExpression': {
      if (parent.object !== child) return parent.computed;
      const name = parent.computed ? (parent.property.type === 'Literal' ? String(parent.property.value) : null) : parent.property.name;
      return name === null || !(resource ? RESOURCE_MEMBERS : FUNCTION_MEMBERS).has(name);
    }
    default:
      return TESTS.has(parent.type) && parent.test === child;
  }
}

export const callSignals: Rule.RuleModule = {
  meta: {
    type: 'problem',
    fixable: 'code',
    docs: { description: 'require calling a signal, memo or resource to read its value' },
    schema: [],
    messages: { call: "'{{name}}' is a getter. Call it as '{{name}}()' to read its value." },
  },
  create(context) {
    return {
      Identifier(node) {
        const kind = identifierKind(context, node);
        if (kind !== 'getter' && kind !== 'resource') return;
        if (!usedAsValue(node, kind === 'resource')) return;
        context.report({ node, messageId: 'call', data: { name: node.name }, fix: (fixer) => fixer.insertTextAfter(node, '()') });
      },
    };
  },
};
