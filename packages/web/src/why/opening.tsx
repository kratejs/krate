import { createSignal, createMemo, onMount, onCleanup } from "@krate/runtime";
import { cities, migrated, result, server, type Result } from "./data";
import { Choice } from "./choice";
import { calmerBy, lessCode } from "./figures";
import { createGlobe } from "./globe";
import { Drawing, PAGES } from "./pages";

const CITIES = cities.map((c) => ({ value: c.id, text: c.name }));
const SITES = migrated.map((s) => ({ value: s.id, text: PAGES[s.id].name }));
const percent = (share: number) => Math.round(share * 100) + "%";
const fixed = (ms: number) => (ms / 1000).toFixed(2);

function Phone(props: { name: string; tone: "next" | "krate"; siteId: string; r: Result; elapsed: number; tapped: number }) {
  const page = () => PAGES[props.siteId];
  const status = () => {
    if (props.tapped >= 0) return props.r.blockingMs ? "Frozen for " + props.r.blockingMs + " ms" : "Never frozen";
    if (props.elapsed >= props.r.fullyLoadedMs) return "Finished";
    if (props.elapsed < props.r.fcpMs) return "Nothing to see yet";
    return props.elapsed < props.r.lcpMs ? "Something shows" : "Main content";
  };
  const button = () => (props.tapped < 0 ? page().button : props.tapped < props.r.blockingMs ? "No response" : "Tapped");
  return (
    <div class={"wy-phone wy-" + props.tone}>
      <div class="wy-glass" aria-hidden="true">
        <div class="wy-screen" data-shown={props.elapsed < props.r.fcpMs ? "none" : props.elapsed < props.r.lcpMs ? "some" : "all"}>
          <p class="wy-screen-top">{page().top}</p>
          <div class="wy-screen-main">
            <Drawing id={props.siteId} />
            <strong>{page().title}</strong>
            <div class="wy-lines"></div>
            <div class="wy-tap">{button()}</div>
          </div>
        </div>
      </div>
      <div class="wy-meter"><i style={"transform: scaleX(" + Math.min(1, props.elapsed / props.r.fullyLoadedMs).toFixed(4) + ")"}></i></div>
      <b>{props.name} {fixed(Math.min(props.elapsed, props.r.fullyLoadedMs))} s</b>
      <span>{status()}</span>
    </div>
  );
}

// Both versions of one page load for a visitor in the chosen city, at the
// times the benchmark measured, in real time.
export function Opening() {
  const calm = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const [cityId, setCityId] = createSignal("london");
  const [siteId, setSiteId] = createSignal(migrated[0].id);
  // Infinity is the finished state: the first render, and after a run.
  const [elapsed, setElapsed] = createSignal(Infinity);
  // How long ago the phones were tapped, or -1.
  const [tapped, setTapped] = createSignal(-1);
  let scene: HTMLDivElement | undefined;
  let canvas: HTMLCanvasElement | undefined;
  let globe: ReturnType<typeof createGlobe> | undefined;
  let frame = 0;

  const next = createMemo(() => result(siteId(), "next", cityId()));
  const krate = createMemo(() => result(siteId(), "krate", cityId()));

  const run = (length: number, set: (ms: number) => void, after: number) => {
    cancelAnimationFrame(frame);
    if (calm) {
      set(after);
      return;
    }
    const start = performance.now();
    set(0);
    const tick = (now: number) => {
      const ms = Math.max(0, now - start);
      if (ms >= length) {
        set(after);
        return;
      }
      set(ms);
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
  };
  const load = () => {
    setTapped(-1);
    run(Math.max(next().fullyLoadedMs, krate().fullyLoadedMs), setElapsed, Infinity);
  };
  const tap = () => {
    setElapsed(Infinity);
    run(Math.max(next().blockingMs, krate().blockingMs), setTapped, Infinity);
  };
  const pickCity = (id: string) => {
    setCityId(id);
    globe?.show(id);
    load();
  };
  const pickSite = (id: string) => {
    setSiteId(id);
    load();
  };

  onMount(() => {
    globe = createGlobe(canvas!, calm);
    globe.show(cityId());
    const theme = new MutationObserver(() => globe?.draw());
    theme.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    const system = window.matchMedia("(prefers-color-scheme: dark)");
    const redraw = () => globe?.draw();
    system.addEventListener("change", redraw);
    // Load both once, when the phones are on screen and have been seen.
    let wait: ReturnType<typeof setTimeout> | undefined;
    const seen = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        seen.disconnect();
        if (!calm) wait = setTimeout(load, 900);
      },
      { threshold: 0.5 },
    );
    seen.observe(scene!);
    onCleanup(() => {
      clearTimeout(wait);
      cancelAnimationFrame(frame);
      seen.disconnect();
      theme.disconnect();
      system.removeEventListener("change", redraw);
      globe?.stop();
    });
  });

  return (
    <section class="wy-opening">
      <div class="wy-wrap">
        <h1>
          Someone in <Choice label="Visitor city" value={cityId()} options={CITIES} onPick={pickCity} /> opens{" "}
          <span class="wy-nb"><Choice label="Kind of website" value={siteId()} options={SITES} onPick={pickSite} />.</span>{" "}
          It takes {fixed(next().fullyLoadedMs)} seconds to load. Rebuilt with Krate, it takes{" "}
          <span class="wy-nb"><em>{fixed(krate().fullyLoadedMs)}</em>.</span>
        </h1>
        <div class="wy-intro">
          <p>
            Krate rebuilds an existing website to send visitors less code: typically {percent(lessCode)} less, across the five
            we moved. The time a phone sat frozen while loading, ignoring taps, <strong>fell by {percent(calmerBy)}</strong>.
          </p>
          <div class="wy-actions">
            <a class="btn btn-primary" href="#try">How to try it</a>
            <a href="#sites">See all five sites</a>
          </div>
        </div>
      </div>
      <div class="wy-scene" ref={scene}>
        <div class="wy-wrap">
          <div class="wy-world"><canvas ref={canvas} width="820" height="820" role="img" aria-label={"Globe with the route from the server in " + server.name + " to the visitor"}></canvas></div>
          <div class="wy-phones">
            <Phone name="Next.js" tone="next" siteId={siteId()} r={next()} elapsed={elapsed()} tapped={tapped()} />
            <Phone name="Krate" tone="krate" siteId={siteId()} r={krate()} elapsed={elapsed()} tapped={tapped()} />
          </div>
        </div>
      </div>
      <div class="wy-wrap wy-controls">
        <button type="button" class="btn btn-secondary" onClick={load}>Load both again</button>
        <button type="button" class="btn btn-secondary" onClick={tap}>Tap both phones</button>
        <p>
          The times are measured, from a server in {server.name}. The pages are drawings. A tap plays all of a
          page's frozen time as one pause; in a real load it can come in pieces.
        </p>
      </div>
    </section>
  );
}
