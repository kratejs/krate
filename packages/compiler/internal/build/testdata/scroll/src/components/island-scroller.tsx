"use client";
// lenis/react code in a Preact island: @krate/scroll resolves to its island build.
import { useState } from 'react';
import { ReactLenis, useLenis } from '@krate/scroll';

function Controls() {
  const [scrolling, setScrolling] = useState('false');
  const lenis = useLenis((l) => {
    (window as any).__lenis = l;
    setScrolling(String(l.isScrolling));
  });
  return (
    <div id="status" style={{ position: 'fixed', bottom: 0, left: 0, zIndex: 2, background: 'white' }}>
      <span id="scrolling">{scrolling}</span>
      <button id="to-s2" onClick={() => lenis?.scrollTo('#s2', { offset: -50 })}>s2</button>
      <button id="stop" onClick={() => lenis?.stop()}>stop</button>
      <button id="start" onClick={() => lenis?.start()}>start</button>
    </div>
  );
}

export default function IslandScroller() {
  return (
    <ReactLenis root options={{ anchors: true }}>
      <Controls />
      <div id="inner" data-lenis-prevent style={{ height: '200px', overflow: 'auto', border: '1px solid' }}>
        <div style={{ height: '2000px' }}>inner scroller</div>
      </div>
      {[1, 2, 3, 4].map((i) => (
        <section key={i} id={`s${i}`} style={{ height: '100vh', borderTop: '1px solid #ccc' }}>
          island section {i}
        </section>
      ))}
    </ReactLenis>
  );
}
