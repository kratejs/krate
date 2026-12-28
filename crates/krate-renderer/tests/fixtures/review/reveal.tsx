import { lazy, useState, Suspense, useLayoutEffect } from 'react';
let resolve;
const Wait = lazy(() => new Promise(done => {resolve = () => done({default: () => <b>done</b>});}));
function Visible() {
  useLayoutEffect(() => {
    document.title += ' setup';
    return () => { document.title += ' cleanup'; };
  }, []);
  return <span style={{display:'inline-flex'}}>hello</span>;
}
export default function Page() {
  const [wait,set] = useState(false);
  return <main><button id="go" onClick={() => set(true)}>wait</button>
    <button id="done" onClick={() => resolve()}>release</button>
    <Suspense fallback={<i>loading</i>}>text<Visible />{wait && <Wait />}</Suspense>
  </main>;
}
