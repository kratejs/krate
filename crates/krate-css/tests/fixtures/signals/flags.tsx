import { createCSSFlags } from '@krate/runtime';

export function FlagsBasic() {
  const [flags, setFlags] = createCSSFlags(['bold', 'italic', 'under line']);
  return (
    <div>
      <button onClick={() => setFlags('bold', !flags.bold())}>B</button>
      <button onClick={() => setFlags('italic', true)}>I</button>
      <button onClick={() => setFlags('under line', false)}>U</button>
      <p showIf={flags.bold()}>bold</p>
      <p showIf={!flags.italic()}>not italic</p>
      <p showIf={flags.bold() && flags.italic()}>both</p>
      <p showIf={flags.is('bold')}>is bold</p>
    </div>
  );
}

export function FlagsComputed() {
  const [flags, setFlags] = createCSSFlags(['bold', 'italic']);
  const italic = 'italic';
  return (
    <div>
      <p showIf={flags[italic]()}>computed identifier</p>
      <p showIf={flags['italic']()}>computed literal</p>
    </div>
  );
}

export function FlagsObject() {
  const [f, setF] = createCSSFlags({ options: ['a', 'b'], as: 'checkbox', label: 'Filters' }, { disabled: ['b'], label: 'Second' });
  return (
    <div>
      <span onClick={() => setF('a', !f.a())}>a</span>
      <span onClick={() => setF('b', !f.b())}>b</span>
      <div showIf={f.a() || f.b()}>any</div>
    </div>
  );
}

export function FlagsVarsAll() {
  const [g, setG] = createCSSFlags(['x'], { vars: { '--x': { x: '1' } } });
  return <div onClick={() => setG('x', true)}>{1}</div>;
}

export function FlagsNoArray() {
  const [h, setH] = createCSSFlags(names);
  return <div>{1}</div>;
}

export function FlagsText() {
  const [k, setK] = createCSSFlags(['a']);
  return <div>{k.a() ? 'yes' : 'no'}</div>;
}

export function FlagsHandle() {
  const fl = createCSSFlags(['p', 'q']);
  return (
    <div>
      <button {...fl.trigger('p')}>p</button>
      <div showIf={fl.is('q')}>q</div>
      <div showIf={fl.p()}>p</div>
    </div>
  );
}
