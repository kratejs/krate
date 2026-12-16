import { createCSSChoice, memo } from '@krate/runtime';

// Options inferred from setter calls, panels and triggers.
export function TabsBasic() {
  const [tab, setTab] = createCSSChoice('overview');
  return (
    <div class="tabs">
      <button onClick={() => setTab('overview')}>Overview</button>
      <button onClick={() => setTab('features')}>Features</button>
      <a onClick={() => { setTab('pricing'); }}>Pricing</a>
      <div showIf={tab() === 'overview'}>Overview content</div>
      <div showIf={tab() === 'features'}>Features content</div>
      <div visibleIf={'pricing' === tab()}>Pricing content</div>
    </div>
  );
}

// Explicit options (array and number literals, hex in TypeScript).
export function ChoiceExplicit() {
  const [size, setSize] = createCSSChoice('m', ['s', 'l']);
  const [n, setN] = createCSSChoice(1, [1, 2, 0x10, 1_000]);
  return (
    <section>
      <button onClick={() => setSize('s')}>S</button>
      <button onClick={() => setSize('m')}>M</button>
      <span onClick={() => setN(16)}>16</span>
      <span onClick={() => setN(1000)}>1000</span>
      <p showIf={size() !== 'l'}>not large</p>
      <p showIf={n() == 2}>two</p>
      <p showIf={n() != 16}>not sixteen</p>
    </section>
  );
}

// The options object: role, label, form name, disabled, anchor,
// transition and per-option custom properties.
export function ChoiceObjectOpts() {
  const [view, setView] = createCSSChoice('x', {
    options: ['x', 'y', 'z w'],
    as: 'tabs',
    label: 'Views',
    name: 'view',
    disabled: ['y'],
    anchor: 'top',
    transition: true,
    vars: { '--c': { x: '"X"', y: '"Y"' }, '--b': { 'z w': 'red' } },
  });
  return (
    <div>
      <button onClick={() => setView('x')}>X</button>
      <button onClick={() => setView('y')}>Y</button>
      <button onClick={() => setView('z w')}>Z</button>
      <div showIf={view() === 'x'}>x</div>
      <div showIf={view() === 'z w'}>zw</div>
      <span>{view()}</span>
    </div>
  );
}

// Handle form: no setter, options from scope.trigger/panel/is.
export function ChoiceHandle() {
  const t = createCSSChoice('a');
  return (
    <div>
      <button {...t.trigger('b')}>B</button>
      <div {...t.panel('c')}>C</div>
      <div showIf={t.is('a')}>A</div>
      <div showIf={t.is('b')}>B panel</div>
      <span>{t.current()}</span>
    </div>
  );
}

// Compound conditions over two scopes, deduped by canonical DNF.
export function ChoiceCompound() {
  const [a, setA] = createCSSChoice('1', ['1', '2', '3']);
  const [b, setB] = createCSSChoice('p', ['p', 'q']);
  return (
    <div>
      <button onClick={() => setA('2')}>2</button>
      <button onClick={() => setB('q')}>q</button>
      <div showIf={a() === '1' && b() === 'q'}>one-q</div>
      <div showIf={b() === 'q' && a() === '1'}>same</div>
      <div showIf={a() === '2' || a() === '3'}>two or three</div>
      <div showIf={!(a() === '1' || b() === 'p')}>de morgan</div>
      <div showIf={(a() === '1' && b() === 'p') || (a() === '1' && b() === 'p')}>dup terms</div>
      <div showIf={!!(a() === '3')}>double not</div>
      <div showIf={a() !== '2'}>negated simple</div>
      <div showIf={a() !== '2'}>negated simple again</div>
    </div>
  );
}

// A contradiction or tautology is not a supported condition.
export function ChoiceContradiction() {
  const [a, setA] = createCSSChoice('1', ['1', '2']);
  return <div showIf={a() === '1' && a() !== '1'}>never</div>;
}

export function ChoiceTautology() {
  const [a, setA] = createCSSChoice('1', ['1', '2']);
  return <div showIf={!(a() === '1' && a() !== '1')}>always</div>;
}

export function ChoiceNotOption() {
  const [size, setSize] = createCSSChoice('m', ['s', 'l']);
  return <button onClick={() => setSize('xl')}>XL</button>;
}

// Rows from a map callback hold triggers and panels.
export function ChoiceMapRows() {
  const [sel, setSel] = createCSSChoice('one', ['one', 'two']);
  const items = ['one', 'two'];
  return (
    <ul>
      {items.map((item) => (
        <li onClick={() => setSel('two')} showIf={sel() === 'one'}>{item}</li>
      ))}
      {items.map(function (item) { return <li>{item}</li>; })}
    </ul>
  );
}

// Panels behind a conditional are only matched by the builder walk.
export function ChoiceConditional(props: { open?: boolean }) {
  const [c, setC] = createCSSChoice('on', ['on', 'off']);
  return (
    <div>
      {props.open ? <div showIf={c() === 'off'}>off</div> : <div showIf={c() !== 'on' && c() !== 'off'}>none</div>}
      {props.open && <button onClick={() => setC('off')}>off</button>}
      <div showIf={c() === 'on'}>on</div>
    </div>
  );
}

// TypeScript folds string concatenation into one literal.
export function ChoiceFold() {
  const [f, setF] = createCSSChoice('a' + 'b', ['ab', 'c' + 'd']);
  return (
    <div>
      <button onClick={() => setF('c' + 'd')}>cd</button>
      <div showIf={f() === 'a' + 'b'}>ab</div>
    </div>
  );
}

// Type assertions and non-null are transparent.
export function ChoiceTyped() {
  const [k, setK] = createCSSChoice<string>('a' as string, ['a', 'b'] as const);
  return (
    <div>
      <button onClick={() => setK!('b' as 'b')}>b</button>
      <div showIf={(k() as string) === 'b'}>b</div>
      <div showIf={k() === ('a' satisfies string)}>a</div>
    </div>
  );
}

export const ArrowTabs = () => {
  const [v, setV] = createCSSChoice('first');
  return (
    <div>
      <button onClick={() => setV('second')}>2</button>
      <div showIf={v() === 'second'}>second</div>
    </div>
  );
};

export const Plain = () => <div class="plain">no signals</div>;

export const Memoized = memo(function Memoized() {
  const [m, setM] = createCSSChoice('x', ['x', 'y']);
  return <div><button onClick={() => setM('y')}>y</button><p showIf={m() === 'y'}>y</p></div>;
});

const Root = () => <div />;
Root.Panel = function () {
  const [p, setP] = createCSSChoice('one', ['one', 'two']);
  return <div><label onClick={() => setP('two')}>t</label><span showIf={p() === 'two'}>two</span></div>;
};
Root.Item = (props: { label?: string }) => {
  const [q, setQ] = createCSSChoice('i', ['i', 'j']);
  return <li onClick={() => setQ('j')}>{props.label}</li>;
};
