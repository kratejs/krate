// Type-checked only (tsc): lenis/react code in a "use client" island.
/** @jsxImportSource preact */

import { useRef } from 'preact/hooks';
import Lenis, { ReactLenis, useLenis, type LenisRef } from './index.js';

export function App() {
  const ref = useRef<LenisRef>(null);
  const lenis: Lenis | undefined = useLenis(({ scroll }) => scroll, [], 0);
  return (
    <ReactLenis root ref={ref} options={{ lerp: 0.1, autoRaf: true }}>
      <button onClick={() => lenis?.scrollTo('#top', { duration: 1 })}>top</button>
      <ReactLenis className="nested" style={{ height: '40vh' }}>
        <p>inner</p>
      </ReactLenis>
    </ReactLenis>
  );
}
