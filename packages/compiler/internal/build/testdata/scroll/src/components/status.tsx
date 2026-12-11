// Scroll state from the nearest instance, as Krate signals.
import { createScrollState, useLenis } from '@krate/scroll';

export default function Status() {
  const state = createScrollState();
  const lenis = useLenis();
  return (
    <div id="status" style="position: fixed; bottom: 0; left: 0; z-index: 2; background: white">
      <span id="scrolling">{String(state.isScrolling())}</span> <span id="stopped">{String(state.isStopped())}</span>{' '}
      <span id="progress">{state.progress().toFixed(2)}</span>
      <button id="stop" onClick={() => lenis.stop()}>stop</button>
      <button id="start" onClick={() => lenis.start()}>start</button>
      <button id="to-s2" onClick={() => lenis.scrollTo('#s2', { offset: -50 })}>s2</button>
    </div>
  );
}
