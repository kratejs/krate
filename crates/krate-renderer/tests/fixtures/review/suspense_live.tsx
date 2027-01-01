import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, useTransition } from 'react';
let open;
function Word({ n }) {
  return <b id="late">late {n}</b>;
}
const Late = lazy(() => new Promise((done) => {
  open = () => done({ default: Word });
}));
const log = (text) => { document.title += ' ' + text; };
// Effects and refs of the content wait until it is shown; its state stays
// while it is hidden.
function Inside() {
  const [n, setN] = useState(0);
  const ref = useRef(null);
  useLayoutEffect(() => {
    log('layout:' + ref.current.isConnected);
    return () => log('unlayout');
  }, []);
  useEffect(() => {
    log('effect');
    return () => log('uneffect');
  }, []);
  return <button id="inside" ref={ref} onClick={() => setN(n + 1)}>inside {n}</button>;
}
function Rows({ items }) {
  return <ul>{items.map((i) => <li key={i}>{i === 2 ? <Late n={i} /> : i}</li>)}</ul>;
}
export default function Page() {
  const [step, setStep] = useState(0);
  const [pending, start] = useTransition();
  return <main>
    <button id="next" onClick={() => setStep(step + 1)}>step {step}</button>
    <button id="open" onClick={() => open()}>open</button>
    <button id="move" onClick={() => start(() => setStep(5))}>{pending ? 'busy' : 'move'}</button>
    {step < 5 && <Suspense fallback={<i>outer {step}</i>}>
      before <Inside />
      {step > 0 && <Suspense fallback={<i>inner</i>}><Rows items={[1, 2, 3]} /></Suspense>}
      {step > 1 && <Late n={step} />} after
    </Suspense>}
  </main>;
}
