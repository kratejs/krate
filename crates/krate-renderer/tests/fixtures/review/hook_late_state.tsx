import { useEffect, useRef, useState, useSyncExternalStore } from "react";

let count = 0;
let notify = () => {};
function subscribe(cb: () => void) {
  notify = cb;
  return () => { notify = () => {}; };
}
function read() {
  return count;
}

export default function Page() {
  const [a, setA] = useState(1);
  const current = !!a;
  useEffect(() => { (window as any).__log.push("current " + current); }, [current]);
  const record = { current };
  const initial = useRef(record);
  useEffect(() => { (window as any).__log.push("record " + record.current); }, [record]);
  useEffect(() => { (window as any).__log.push("render"); });
  const b = useSyncExternalStore(subscribe, read, read);
  const [c, setC] = useState(0);
  return <div>
    <button id="early" onClick={() => setA(0)}>{a}</button>
    <button id="store" onClick={() => { count++; notify(); }}>{b}</button>
    <button id="late" onClick={() => setC(c + 1)}>{c}</button>
    {initial.current === record ? "initial" : "updated"}
  </div>;
}
