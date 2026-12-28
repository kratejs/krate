'use client';
import { useCount } from './count';
import { Tip } from './tip';
export function PreactTip() {
  return <div><span id="preact-n">{useCount().n}</span><Tip id="preact" /></div>;
}
