import { createCSSChoice, createCSSToggle } from '@krate/runtime';

// Declarations inside blocks are found (the walk recurses).
export function NestedDecl(props: { on?: boolean }) {
  if (props.on) {
    const [inner, setInner] = createCSSToggle(false);
  }
  try {
    const [t, setT] = createCSSChoice('a', ['a', 'b']);
  } finally {
  }
  return <div>x</div>;
}

// Statements that do not touch the state are fine, nested functions
// included.
export function Unrelated() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  const label = 'L';
  function helper() {
    return label;
  }
  outer: for (const x of [1]) {
    setT('b');
  }
  return (
    <div title={label}>
      <button onClick={() => setT('b')}>b</button>
      <div showIf={t() === 'b'}>{helper()}</div>
    </div>
  );
}

// Uppercase intrinsic check: a component element may receive the scope.
export function PassesScope() {
  const s = createCSSChoice('a', ['a', 'b']);
  return (
    <>
      <Child scope={s} />
      <Other.Part value={s.is('a')} />
      <div showIf={s.is('b')}>b</div>
      {s.current()}
    </>
  );
}

// A panel nested in a panel, and a JSX attribute holding JSX.
export function NestedPanels() {
  const [a, setA] = createCSSChoice('x', ['x', 'y']);
  const [b, setB] = createCSSToggle(true);
  return (
    <main>
      <div showIf={a() === 'x'}>
        <div showIf={b()}>
          <button onClick={() => setB(!b())}>t</button>
        </div>
      </div>
      <Slot render={<div showIf={a() === 'y'}>y</div>} />
      <button onClick={() => setA('y')}>y</button>
    </main>
  );
}

// Non-handler shapes: block body with return, function expression.
export function HandlerShapes() {
  const [h, setH] = createCSSChoice('a', ['a', 'b', 'c']);
  return (
    <div>
      <button onClick={() => { return setH('b'); }}>b</button>
      <button onClick={function () { setH('c'); }}>c</button>
    </div>
  );
}

export function BareHandler() {
  const [h, setH] = createCSSChoice('a', ['a', 'b']);
  return <button onClick={setH}>bare</button>;
}

export function PassesScopeDiv() {
  const s = createCSSChoice('a', ['a', 'b']);
  return (
    <div>
      <Child scope={s} />
      {s.current()}
      {s.trigger('b')}
    </div>
  );
}

export default function () {
  const [d, setD] = createCSSChoice('a', ['a']);
  return <div showIf={d() === 'a'}>a</div>;
}

class Legacy extends Component {
  render() {
    return <div>legacy</div>;
  }
}

for (const x of []) {
  function LoopDeclared() {
    const [l, setL] = createCSSToggle(false);
    return <div onClick={() => setL(!l())}>l</div>;
  }
}

const lower = () => {
  const [z, setZ] = createCSSToggle(false);
  return <div />;
};
