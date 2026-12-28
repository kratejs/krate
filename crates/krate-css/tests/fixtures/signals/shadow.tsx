import { createCSSChoice } from '@krate/runtime';

// Go's TypeScript parser renames shadowing bindings the way esbuild prints
// them (`t` in a nested block becomes `t2`); krate-frontend's rename pass
// does the same, so these match Go.
export function NestedCapture() {
  const [t, setT] = createCSSChoice('a', ['a', 'b']);
  function setT2() {}
  {
    function t() {}
  }
  return <div>x</div>;
}

export function MapParamShadow() {
  const [tab, setTab] = createCSSChoice('a', ['a', 'b']);
  const tabs = [{ label: 'A' }];
  return (
    <div>
      <button onClick={() => setTab('b')}>b</button>
      {tabs.map((tab) => <span>{tab.label}</span>)}
    </div>
  );
}
