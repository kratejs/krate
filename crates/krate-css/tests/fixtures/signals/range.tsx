import { createCSSRange } from '@krate/runtime';

export function Stepper() {
  const [step, setStep] = createCSSRange(2, { min: 1, max: 5 });
  return (
    <div>
      <button onClick={() => setStep(step() - 1)}>-</button>
      <button onClick={() => setStep(step() + 1)}>+</button>
      <button onClick={() => setStep(5)}>end</button>
      <div class="krc-fill" />
      <p showIf={step() === 3}>three</p>
      <span>{step()}</span>
    </div>
  );
}

// Sixteen steps: 100/16 percentages exercise one-decimal rounding.
export function Progress() {
  const [p, setP] = createCSSRange(0, { min: 0, max: 16, step: 1, as: 'radiogroup' });
  return (
    <div>
      <button onClick={() => setP(p() + 1)}>next</button>
    </div>
  );
}

export function RangeSteps() {
  const [r, setR] = createCSSRange(10, { min: 0x0, max: 0b10100, step: 5 });
  return <div><button onClick={() => setR(r() + 5)}>+5</button><p showIf={r() !== 10}>moved</p></div>;
}

export function RangeDefaults() {
  const [d, setD] = createCSSRange(0);
  return <div><button onClick={() => setD(d() - 1)}>-</button></div>;
}

export function RangeNotInteger() {
  const [x, setX] = createCSSRange(1, { min: 0, max: 2, step: 0.5 });
  return <div onClick={() => setX(1)}>x</div>;
}

export function RangeOffGrid() {
  const [y, setY] = createCSSRange(3, { min: 0, max: 10, step: 2 });
  return <div onClick={() => setY(4)}>y</div>;
}

export function RangeNonLiteral() {
  const [w, setW] = createCSSRange(start, { min: 0 });
  return <div onClick={() => setW(4)}>w</div>;
}

export function RangeNegativeStep() {
  const [v, setV] = createCSSRange(0, { min: 0, max: 4, step: '-1' });
  return <div onClick={() => setV(4)}>v</div>;
}
