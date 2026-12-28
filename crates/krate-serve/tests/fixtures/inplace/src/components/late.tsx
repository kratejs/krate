'use client';
import { useState } from 'react';
let ready = false;
let wait: Promise<void> | null = null;
function Gate({ children }: any) {
  if (typeof window !== 'undefined' && !ready) {
    if (!wait) wait = new Promise<void>((done) => { (window as any).__openLate = () => { ready = true; done(); }; });
    throw wait;
  }
  return <div id="gate">{children}</div>;
}
export function Late({ side, children }: any) {
  const [n, setN] = useState(0);
  return <div id="late"><button id="late-btn" onClick={() => setN(n + 1)}>late {n}</button><Gate>{children}<aside id="aside">{side}</aside></Gate></div>;
}
