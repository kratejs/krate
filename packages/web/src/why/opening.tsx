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
      <div class="wy-device" aria-hidden="true">
        <i class="wy-key wy-key-action"></i><i class="wy-key wy-key-up"></i><i class="wy-key wy-key-down"></i>
        <i class="wy-key wy-key-side"></i><i class="wy-key wy-key-camera"></i>
        <div class="wy-screen" data-page={props.siteId} data-shown={props.elapsed < props.r.fcpMs ? "none" : props.elapsed < props.r.lcpMs ? "some" : "all"}>
          <div class="wy-status">
            <span>9:41</span>
            <svg viewBox="0 0 78 14">
              <path d="M0 9.5h3.4v4H0zM5 7h3.4v6.5H5zM10 4h3.4v9.5H10zM15 1h3.4v12.5H15z" />
              <path d="M33.5 1.2c3.3 0 6.3 1.3 8.5 3.4l-1.7 1.8a9.8 9.8 0 0 0-13.6 0L25 4.6a12.2 12.2 0 0 1 8.5-3.4zm0 4.3c2.1 0 4 .8 5.5 2.2l-1.8 1.8a5.4 5.4 0 0 0-7.4 0L28 7.7a7.9 7.9 0 0 1 5.5-2.2zm0 4.3c1 0 1.9.4 2.5 1l-2.5 2.7-2.5-2.7c.6-.6 1.5-1 2.5-1z" />
              <path d="M51.5 1h19A3.5 3.5 0 0 1 74 4.5v5a3.5 3.5 0 0 1-3.5 3.5h-19A3.5 3.5 0 0 1 48 9.5v-5A3.5 3.5 0 0 1 51.5 1zM75.3 5c1 .3 1.7 1.1 1.7 2s-.7 1.7-1.7 2z" />
            </svg>
          </div>
          <div class="wy-web">
            <p class="wy-web-top"><span>{page().top}</span><svg viewBox="0 0 18 12"><path d="M0 1h18M0 6h18M0 11h18" /></svg></p>
            <div class="wy-web-main">
              <Drawing id={props.siteId} />
              <small>{page().note}</small>
              <strong>{page().title}</strong>
              <p>{page().text}</p>
              <div class="wy-tap">{button()}</div>
              <div class="wy-more"><i style={"background: " + page().tints[0]}></i><span>{page().more[0]}</span></div>
              <div class="wy-more"><i style={"background: " + page().tints[1]}></i><span>{page().more[1]}</span></div>
            </div>
          </div>
          <div class="wy-browser">
            <span><svg viewBox="0 0 8 14"><path d="M7 1L1 7l6 6" /></svg></span>
            <span class="wy-address"><b>{page().host}</b><i style={"transform: scaleX(" + Math.min(1, props.elapsed / props.r.fullyLoadedMs).toFixed(3) + ")"} data-done={props.elapsed >= props.r.fullyLoadedMs ? "yes" : "no"}></i></span>
            <span><svg viewBox="0 0 16 4"><circle cx="2" cy="2" r="1.7" /><circle cx="8" cy="2" r="1.7" /><circle cx="14" cy="2" r="1.7" /></svg></span>
          </div>
          <i class="wy-home"></i>
          <i class="wy-island"></i>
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
