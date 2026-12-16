import { createCSSChoice, createCSSToggle } from '@krate/runtime';

// Property keys as Go reads them: quoted, numeric (normalized in
// TypeScript), computed.
export function NumericKeys() {
  const [v, setV] = createCSSChoice('1', { options: ['1', '2', '10'], vars: { '--n': { 1: '"one"', 2.0: '"two"', 0xa: '"ten"' } } });
  return (
    <div>
      <button onClick={() => setV('2')}>2</button>
      <button onClick={() => setV('10')}>10</button>
    </div>
  );
}

export function ComputedKeys() {
  const [c, setC] = createCSSChoice('a', { ['options']: ['a', 'b'], ['as']: 'listbox', 'label': 'Pick' });
  return <div><button onClick={() => setC('b')}>b</button></div>;
}

export function MethodKeys() {
  const [m, setM] = createCSSToggle(false, { label() { return 'x'; }, get as() { return 'switch'; } });
  return <div onClick={() => setM(true)}>m</div>;
}

export function LiteralValues() {
  const [w, setW] = createCSSChoice('a', { options: ['a', `b`], label: 42, name: true, anchor: 'nowhere' });
  return <div onClick={() => setW('a')}>w</div>;
}

export function SpreadOptions() {
  const [s, setS] = createCSSChoice('a', ['a', ...more]);
  return <div onClick={() => setS('a')}>s</div>;
}

export function HoleOptions() {
  const [, setH] = createCSSChoice('a', ['a', , 'b']);
  return <div onClick={() => setH('a')}>h</div>;
}

export function LegacyArrayFlags() {
  const [t, setT] = createCSSChoice('x', ['x', 'y'], { vars: { '--q': { x: 'a', y: 'b' } } });
  return (
    <div>
      <button onClick={() => setT('y')}>y</button>
      <p showIf={t() === 'y'}>y</p>
    </div>
  );
}
