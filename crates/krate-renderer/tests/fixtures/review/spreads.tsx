import { useState } from 'react';
function Child({ ignored, ...rest }) {
  return <p>{rest.label || 'empty'}</p>;
}
export default function Page() {
  const [on, set] = useState(false);
  return <div><button id="go" {...{title: on ? 'yes' : 'no'}} title="fixed" onClick={() => set(!on)}>toggle</button>
    <Child {...(on ? {label:'ready'} : {})} /></div>;
}
