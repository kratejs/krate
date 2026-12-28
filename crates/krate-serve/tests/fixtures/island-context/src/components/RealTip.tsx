'use client';
import { Canvas } from 'fake-canvas';
import { useCount } from './count';
import { Tip } from './tip';
export function RealTip() {
  return <div><span id="real-n">{useCount().n}</span><Tip id="real" /><Canvas id="cv" width={4} height={4} /></div>;
}
