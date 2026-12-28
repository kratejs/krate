import { createCSSChoice, createCSSRange } from '@krate/runtime';

// JavaScript keeps number literals as written.
export function JsRange() {
  const [r, setR] = createCSSRange(0x2, { max: 0x10 });
  return <div onClick={() => setR(r() + 1)}>r</div>;
}

export function JsChoice() {
  const [c, setC] = createCSSChoice(1.50, [1.50, 2e1]);
  return (
    <div>
      <button onClick={() => setC(2e1)}>20</button>
      <p showIf={c() === 1.50}>one and a half</p>
    </div>
  );
}

export function JsNoFold() {
  const [c, setC] = createCSSChoice('ab', ['ab']);
  return <p showIf={c() === 'a' + 'b'}>no folding in js</p>;
}

export function JsNumericKeys() {
  const [v, setV] = createCSSChoice('1', { options: ['1', '2'], vars: { '--n': { 1: '"one"', 2.0: '"two"' } } });
  return <div><button onClick={() => setV('2')}>2</button></div>;
}
