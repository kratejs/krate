import { createCSSChoice, createCSSGroup, createCSSFlags } from '@krate/runtime';

// Scope roots whose options come from call-site parts (see parts.json).
export function PartsChoice(props: { children?: any }) {
  const tab = createCSSChoice('', { as: 'tabs' });
  return <div class="root">{props.children}</div>;
}

export function PartsChoiceInitial(props: { children?: any }) {
  const tab = createCSSChoice('', { as: 'tabs' });
  return <div class="root">{props.children}</div>;
}

export function PartsGroup(props: { children?: any }) {
  const g = createCSSGroup(null, { as: 'accordion' });
  return <div>{props.children}</div>;
}

export function PartsExplicit(props: { children?: any }) {
  const s = createCSSChoice('a', { options: ['a', 'b', 'c'] });
  return <div>{props.children}</div>;
}

export function PartsFlags(props: { children?: any }) {
  const f = createCSSFlags({ as: 'checkbox' });
  return <div>{props.children}</div>;
}

export function PartsTwoScopes(props: { children?: any }) {
  const first = createCSSChoice('');
  const second = createCSSChoice('');
  return <div>{props.children}</div>;
}

export function PartsEmpty(props: { children?: any }) {
  const tab = createCSSChoice('z');
  return <div>{props.children}</div>;
}

export function Namespaced() {
  const [v, setV] = createCSSChoice('a', ['a', 'b']);
  return (
    <div>
      <button onClick={() => setV('b')}>b</button>
      <p showIf={v() === 'b'}>b</p>
    </div>
  );
}
