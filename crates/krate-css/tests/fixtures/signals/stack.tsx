import { createCSSStack } from '@krate/runtime';

export function Drilldown() {
  const [stack, { push, pop, clear }] = createCSSStack(['home'], { label: 'Menu' });
  return (
    <div>
      <div showIf={stack.top() === 'home'}>
        <button onClick={() => push('settings')}>Settings</button>
        <button onClick={() => push('profile')}>Profile</button>
      </div>
      <div showIf={stack.top() === 'settings'}>
        <button onClick={() => push('wifi')}>Wifi</button>
        <button onClick={() => pop()}>Back</button>
      </div>
      <div showIf={stack.peek() === 'wifi'}>
        <button onClick={() => clear()}>Home</button>
        <button onClick={() => push('nowhere')}>bad</button>
      </div>
      <div showIf={stack.top() === 'profile' || stack.top() === 'wifi'}>leaf</div>
      <span>{stack.top()}</span>
    </div>
  );
}

// The direct setter form selects a node.
export function StackSetter() {
  const [nav, setNav, extra] = createCSSStack(['a', 'b']);
  return (
    <div>
      <button onClick={() => setNav('b')}>b</button>
      <div showIf={nav() === 'b'}>b</div>
    </div>
  );
}

export function StackNoDestructure() {
  const s = createCSSStack(['root']);
  return <div showIf={s.top() === 'root'}>r</div>;
}

export function StackEmpty() {
  const [st, { push }] = createCSSStack([]);
  return <div onClick={() => push('x')}>x</div>;
}

export function StackRenamed() {
  const [st, { push: go, pop: back }] = createCSSStack(['x']);
  return (
    <div>
      <button onClick={() => go('y')}>y</button>
      <button onClick={() => back()}>back</button>
    </div>
  );
}
