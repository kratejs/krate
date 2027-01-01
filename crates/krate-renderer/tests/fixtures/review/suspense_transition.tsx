import { Suspense, use, useState, useTransition } from 'react';
const gates = new Map();
function load(name) {
  if (!gates.has(name)) {
    let open;
    const promise = new Promise((done) => { open = () => done('data of ' + name); });
    gates.set(name, { promise, open });
  }
  return gates.get(name);
}
load('a').open();
function Data({ of }) {
  return <b id="data">{use(load(of).promise)}</b>;
}
// What is shown stays while a transition waits; any other update shows the
// fallback.
export default function Page() {
  const [name, setName] = useState('a');
  const [pending, start] = useTransition();
  return <main>
    <button id="slow" onClick={() => start(() => setName('b'))}>{pending ? 'busy' : 'slow'}</button>
    <button id="later" onClick={() => setTimeout(() => start(() => setName('c')))}>later</button>
    <button id="fast" onClick={() => setName('d')}>fast</button>
    <button id="open" onClick={() => ['b', 'c', 'd'].forEach((n) => gates.has(n) && load(n).open())}>open</button>
    <Suspense fallback={<i>loading</i>}><Data of={name} /> shown</Suspense>
  </main>;
}
