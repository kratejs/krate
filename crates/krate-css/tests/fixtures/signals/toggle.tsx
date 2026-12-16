import { createCSSToggle } from '@krate/runtime';

export function ToggleBasic() {
  const [on, setOn] = createCSSToggle(false);
  return (
    <div>
      <button onClick={() => setOn(!on())}>Toggle</button>
      <div showIf={on()}>On</div>
      <div showIf={!on()}>Off</div>
      <span>{on()}</span>
    </div>
  );
}

export function ToggleLiteral() {
  const [open, setOpen] = createCSSToggle(true, { as: 'switch', label: 'Dark mode', name: 'dark' });
  return (
    <label class="switch" onClick={() => setOpen(false)}>
      <span showIf={open()}>dark</span>
    </label>
  );
}

// The handle API: on(), off() and is(bool).
export function ToggleHandle() {
  const t = createCSSToggle(false, { aria: false, transition: true });
  return (
    <div>
      <button {...t.trigger()}>t</button>
      <div showIf={t.on()}>on</div>
      <div showIf={t.off()}>off</div>
      <div showIf={t.is(false)}>is false</div>
      <span>{t.current()}</span>
    </div>
  );
}

export function ToggleAriaOverrides() {
  const [x, setX] = createCSSToggle(false, {
    as: 'disclosure',
    aria: { role: 'switch', 'panel-role': 'region', 'container-role': 'group', 'aria-live': 'polite', busy: true },
    vars: { '--state': { on: '"open"', off: '"shut"' } },
  });
  return (
    <div>
      <button onClick={() => setX(true)}>x</button>
      <div showIf={x()}>open</div>
    </div>
  );
}

export function ToggleAriaString() {
  const [y, setY] = createCSSToggle(false, { aria: 'structural', as: 'accordion' });
  return (
    <div>
      <div onClick={() => setY(!y())}>y</div>
      <section showIf={y()}>y</section>
    </div>
  );
}

export function ToggleBadInitial() {
  const [z, setZ] = createCSSToggle('yes');
  return <div onClick={() => setZ(!z())}>z</div>;
}

export function ToggleNumberInitial() {
  const [z, setZ] = createCSSToggle(1);
  return <div onClick={() => setZ(!z())}>z</div>;
}

export function ToggleNoArgs() {
  const [z, setZ] = createCSSToggle();
  return <div>{z}</div>;
}

// Single-element toggle: the scope anchor is also the trigger.
export function ToggleSelf() {
  const [s, setS] = createCSSToggle(false);
  return <button onClick={() => setS(!s())}>self</button>;
}
