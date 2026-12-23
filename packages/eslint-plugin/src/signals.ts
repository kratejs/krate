import type { Rule, Scope } from 'eslint';

export type Kind = 'getter' | 'setter' | 'resource';

type Node = Rule.Node;

const RUNTIME = '@krate/runtime';

export function unwrap(node: any): any {
  let at = node;
  while (at && (at.type === 'TSAsExpression' || at.type === 'TSNonNullExpression' || at.type === 'TSSatisfiesExpression' || at.type === 'ChainExpression')) at = at.expression;
  return at;
}

export function importedName(scope: Scope.Scope, callee: any): string | null {
  if (callee?.type !== 'Identifier') return null;
  const variable = resolve(scope, callee.name);
  const def = variable?.defs[0];
  if (def?.type !== 'ImportBinding') return null;
  const parent = def.parent as any;
  const spec = def.node as any;
  if (parent?.source?.value !== RUNTIME || spec.type !== 'ImportSpecifier') return null;
  return spec.imported.name ?? spec.imported.value;
}

export function resolve(scope: Scope.Scope | null, name: string): Scope.Variable | null {
  for (let at = scope; at; at = at.upper) {
    const found = at.set.get(name);
    if (found) return found;
  }
  return null;
}

export function kindOf(context: Rule.RuleContext, variable: Scope.Variable | null): Kind | null {
  const def = variable?.defs[0];
  if (def?.type !== 'Variable') return null;
  const declarator = def.node as any;
  const init = unwrap(declarator.init);
  if (init?.type !== 'CallExpression') return null;
  const creator = importedName(context.sourceCode.getScope(init.callee), init.callee);
  if (!creator) return null;
  if (creator === 'createMemo') return declarator.id.type === 'Identifier' ? 'getter' : null;
  if (declarator.id.type !== 'ArrayPattern') return null;
  const at = declarator.id.elements.indexOf(def.name);
  if (creator === 'createSignal' || creator === 'createReducer') return at === 0 ? 'getter' : at === 1 ? 'setter' : null;
  if (creator === 'createResource') return at === 0 ? 'resource' : null;
  return null;
}

export function identifierKind(context: Rule.RuleContext, node: any): Kind | null {
  if (node?.type !== 'Identifier') return null;
  return kindOf(context, resolve(context.sourceCode.getScope(node as Node), node.name));
}

export function readCall(context: Rule.RuleContext, node: any): string | null {
  const call = unwrap(node);
  if (call?.type !== 'CallExpression') return null;
  const kind = identifierKind(context, call.callee);
  return kind === 'getter' || kind === 'resource' ? call.callee.name : null;
}
