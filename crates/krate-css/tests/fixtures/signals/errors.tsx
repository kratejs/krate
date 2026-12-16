import { createCSSChoice, createCSSFlags } from '@krate/runtime';

export function UnknownRole() {
  const [t, setT] = createCSSChoice('a', { as: 'tabz' });
  return <div onClick={() => setT('a')}>x</div>;
}

export function HoverSetter() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <div onMouseEnter={() => setT('b')}>x</div>;
}

export function HandlerWithExtra() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <button onClick={() => { setT('b'); track(); }}>x</button>;
}

export function DynamicOption() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <button onClick={() => setT(next)}>x</button>;
}

export function UnsupportedShowIf() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <div showIf={t() === other}>x</div>;
}

export function DynamicAttribute() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <div class={t()}>x</div>;
}

export function RenderedText() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <div>{t() + '!'}</div>;
}

export function FragmentText() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <>{t()}{setT}</>;
}

export function AssignedVariable() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  const copy = t();
  return <div>{copy}</div>;
}

export function ReturnedOutside(props: { x?: boolean }) {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  if (props.x) {
    return t();
  }
  return <div>x</div>;
}

export function UsedInStatement() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  console.log(t());
  return <div>x</div>;
}

export function ConditionOutside() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  if (t() === 'a') {
    track();
  }
  return <div>x</div>;
}

export function LoopHeader() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  for (let i = 0; i < t(); i++) {}
  return <div>x</div>;
}

export function ForOfHeader() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  for (const x of [t()]) {
    track(x);
  }
  return <div>x</div>;
}

export function WhileHeader() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  while (t()) {}
  return <div>x</div>;
}

export function SwitchOutside() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  switch (t()) {
    default:
  }
  return <div>x</div>;
}

export function TryBody() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  try {
    setT('b');
  } catch (e) {
    track(e);
  }
  return <div>x</div>;
}

export function DoWhileBody() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  do {
    setT('b');
  } while (false);
  return <div>x</div>;
}

export function NotLabelable() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <section onClick={() => setT('b')}>x</section>;
}

export function NoReturn() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
}

export function ReturnNotJSX() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return null;
}

export function VarsNotObject() {
  const [t, setT] = createCSSChoice('a', { options: ['a'], vars: 5 });
  return <div>x</div>;
}

export function VarsPropNotObject() {
  const [t, setT] = createCSSChoice('a', { options: ['a'], vars: { '--x': 5 } });
  return <div>x</div>;
}

export function VarsValueNotLiteral() {
  const [t, setT] = createCSSChoice('a', { options: ['a'], vars: { '--x': { a: value } } });
  return <div>x</div>;
}

export function VarsSpread() {
  const [t, setT] = createCSSChoice('a', { options: ['a'], vars: { '--x': { ...base } } });
  return <div>x</div>;
}

export function InitialNotLiteral() {
  const [t, setT] = createCSSChoice(initialTab);
  return <div>x</div>;
}

export function InitialSpread() {
  const [t, setT] = createCSSChoice(...args);
  return <div>x</div>;
}

export function FlagsHandlerShape() {
  const [f, setF] = createCSSFlags(['a']);
  return <button onClick={() => setF('a', maybe)}>x</button>;
}

export function ComponentPassesScope() {
  const t = createCSSChoice('a', ['a', 'b']);
  return <Child scope={t} onPick={() => t.trigger('b')} />;
}

export function MultipleErrors() {
  const [a, setA] = createCSSChoice(x);
  const [b, setB] = createCSSChoice('b', { as: 'nope' });
  return <div>x</div>;
}

export function KeyHandler() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <input onKeyDown={() => setT('b')} />;
}

export function SpreadAttribute() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  return <div {...{ onClick: () => setT('b') }}>x</div>;
}
