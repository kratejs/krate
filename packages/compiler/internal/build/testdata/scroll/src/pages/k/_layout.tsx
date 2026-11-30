// A root <SmoothScroll> in a layout: it stays mounted across soft
// navigations between /k pages, and the router scrolls through it.
import { SmoothScroll, type LenisRef } from '@krate/scroll';
import '@krate/scroll/style.css';

export default function KLayout(props: { children?: any }) {
  return (
    <SmoothScroll
      root
      options={{ anchors: true, stopInertiaOnNavigate: true }}
      ref={(r: LenisRef) => {
        (window as any).__lenis = r.lenis;
        (window as any).__mounts = ((window as any).__mounts || 0) + (r.lenis ? 1 : 0);
      }}
    >
      <nav id="nav" style="position: fixed; top: 0; right: 0; z-index: 2; background: white">
        <Link href="/k" id="to-home">home</Link> <Link href="/k/other" id="to-other">other</Link>{' '}
        <Link href="/k/snap" id="to-snap">snap</Link> <a href="#s3" id="hash-link">s3</a>
      </nav>
      {props.children}
    </SmoothScroll>
  );
}
