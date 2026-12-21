import { createSignal, createMemo, createRoot, onMount, onCleanup } from "@krate/runtime";
import { cities, sites, server, result, seconds, type Result } from "./data";

// Google's 2016 figure: 53% of mobile visits are abandoned past 3 seconds.
const ABANDON_MS = 3000;

function Lane(props: { name: string; note: string; tone: "next" | "krate"; r: Result; elapsed: number; axis: number }) {
  const shown = () => Math.min(props.elapsed, props.r.fullyLoadedMs);
  const arrived = () => props.elapsed >= props.r.lcpMs;
  const state = () =>
    props.elapsed < props.r.fcpMs ? "blank" : !arrived() ? "partial" : props.elapsed < props.r.fullyLoadedMs ? "ready" : "done";
  const left = () => !arrived() && props.elapsed >= ABANDON_MS ? "yes" : props.elapsed === Infinity && props.r.lcpMs >= ABANDON_MS ? "yes" : "no";
  const status = () =>
    left() === "yes"
      ? "Over half of mobile visitors have left"
      : state() === "blank"
        ? "Blank screen"
        : state() === "partial"
          ? "Page appearing"
          : state() === "ready"
            ? "Readable, still loading"
            : "Finished loading";
  return (
    <div class={"wy-lane wy-lane-" + props.tone} data-state={state()} data-left={left()}>
      <div class="wy-phone" aria-hidden="true">
        <span class="wy-phone-screen"><i></i><i></i><i></i><i></i></span>
      </div>
      <div class="wy-lane-main">
        <div class="wy-lane-head">
          <strong>{props.name}</strong>
          <span class="wy-lane-note">{props.note}</span>
          <span class="wy-lane-status">{status()}</span>
        </div>
        <div class="wy-track">
          <span class="wy-bar" style={"transform: scaleX(" + (shown() / props.axis).toFixed(4) + ")"}></span>
          <span class="wy-mark" data-on={arrived() ? "yes" : "no"} style={"left: " + ((props.r.lcpMs / props.axis) * 100).toFixed(2) + "%"}></span>
        </div>
      </div>
      <div class="wy-lane-time">
        <span class="wy-time">{arrived() ? seconds(props.r.lcpMs) : (shown() / 1000).toFixed(2) + "\u00A0s"}</span>
        <span class="wy-time-label">{arrived() ? "to main content" : "waiting"}</span>
      </div>
    </div>
  );
}

// Both versions of one site load for a visitor in the chosen city, at the
// times the benchmark measured, in real time.
export function Race() {
  const calm = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const [cityId, setCityId] = createSignal("sydney");
  const [siteId, setSiteId] = createSignal(sites[0].id);
  // Infinity shows the finished state: the first render, and after a run.
  const [elapsed, setElapsed] = createSignal(Infinity);
  const [running, setRunning] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let slot: HTMLDivElement | undefined;
  let frame = 0;

  const city = createMemo(() => cities.find((c) => c.id === cityId())!);
  const next = createMemo(() => result(siteId(), "next", cityId()));
  const krate = createMemo(() => result(siteId(), "krate", cityId()));
  const end = createMemo(() => Math.max(next().fullyLoadedMs, krate().fullyLoadedMs));
  const axis = createMemo(() => Math.ceil(end() / 1000) * 1000);
  const ticks = createMemo(() => Array.from({ length: axis() / 1000 + 1 }, (_, i) => i));

  const stop = () => {
    cancelAnimationFrame(frame);
    setRunning(false);
  };
  const play = () => {
    stop();
    if (calm) {
      setElapsed(Infinity);
      return;
    }
    const start = performance.now();
    setElapsed(0);
    setRunning(true);
    const tick = (now: number) => {
      const t = now - start;
      if (t >= end()) {
        setElapsed(Infinity);
        setRunning(false);
        return;
      }
      setElapsed(t);
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
  };
  const pickCity = (id: string) => {
    setCityId(id);
    play();
  };

  onMount(() => {
    // Play once, the first time the race is on screen.
    const seen = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          seen.disconnect();
          play();
        }
      },
      { threshold: 0.4 },
    );
    seen.observe(root!);
    // three.js is large next to the rest of this page, so the globe is a
    // separate chunk, fetched once the race is close to the viewport.
    let alive = true;
    let disposeGlobe: (() => void) | undefined;
    const near = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          near.disconnect();
          import("./globe-entry").then((m) => {
            if (!alive || !slot?.isConnected) return;
            disposeGlobe = createRoot((dispose) => {
              m.mountGlobe(slot!, { cityId: () => cityId(), running: () => running(), calm, onPick: (id: string) => pickCity(id) });
              return dispose;
            });
          });
        }
      },
      { rootMargin: "200px" },
    );
    near.observe(root!);
    onCleanup(() => {
      alive = false;
      disposeGlobe?.();
      disposeGlobe = undefined;
      near.disconnect();
      seen.disconnect();
      stop();
    });
  });

  const verdict = () => {
    const n = next();
    const k = krate();
    const where = "For a visitor in " + city().name + ", ";
    const finish =
      k.fullyLoadedMs < n.fullyLoadedMs
        ? "the Krate version finishes loading in " + seconds(k.fullyLoadedMs) + " against " + seconds(n.fullyLoadedMs) + " for the Next.js original"
        : "the Next.js original finishes loading in " + seconds(n.fullyLoadedMs) + " against " + seconds(k.fullyLoadedMs) + " for the Krate version";
    const main =
      Math.abs(k.lcpMs - n.lcpMs) < 50
        ? "Both show their main content after about " + seconds(k.lcpMs) + "."
        : k.lcpMs < n.lcpMs
          ? "Its main content is on screen after " + seconds(k.lcpMs) + ", against " + seconds(n.lcpMs) + "."
          : "The browser reports the main content after " + seconds(n.lcpMs) + " on Next.js and " + seconds(k.lcpMs) + " on Krate.";
    return where + finish + ". " + main;
  };

  return (
    <div class="wy-race" ref={root}>
      <div class="wy-race-globe">
        <div class="wy-globe-slot" ref={slot}><div class="wy-globe wy-globe-wait"></div></div>
        <p class="wy-globe-key">
          <span><i class="wy-key wy-key-server"></i>Server: {server.name}, {server.country}</span>
          <span><i class="wy-key wy-key-visitor"></i>Visitor: {city().name}, {city().country}</span>
          <span class="wy-globe-rtt">{city().rttMs} ms there and back</span>
        </p>
      </div>

      <div class="wy-race-panel">
        <fieldset class="wy-pick">
          <legend>Where is the visitor?</legend>
          <div class="wy-chips">
            {cities.map((c) => (
              <button type="button" key={c.id} aria-pressed={cityId() === c.id ? "true" : "false"} onClick={() => pickCity(c.id)}>{c.name}</button>
            ))}
          </div>
        </fieldset>
        <div class="wy-pick-row">
          <label class="wy-site">
            <span>Which site?</span>
            <select
              onChange={(e) => {
                setSiteId((e.target as HTMLSelectElement).value);
                play();
              }}
            >
              {sites.map((s) => (
                <option key={s.id} value={s.id} selected={s.id === siteId()}>{s.kind}</option>
              ))}
            </select>
          </label>
          <button type="button" class="btn btn-secondary wy-replay" onClick={play}>Play again</button>
        </div>

        <div class="wy-lanes">
          <Lane name="Next.js" note="the original" tone="next" r={next()} elapsed={elapsed()} axis={axis()} />
          <Lane name="Krate" note="the same site, migrated" tone="krate" r={krate()} elapsed={elapsed()} axis={axis()} />
          <div class="wy-axis" aria-hidden="true">
            {ticks().map((s) => (
              <span key={s} class={s * 1000 === ABANDON_MS ? "wy-tick wy-tick-leave" : "wy-tick"} style={"left: " + ((s * 1000) / axis() * 100).toFixed(2) + "%"}>{s} s</span>
            ))}
          </div>
        </div>

        <p class="wy-race-key">
          <span><i class="wy-key-mark"></i>Main content on screen</span>
          <span>End of bar: finished loading</span>
          <span showIf={axis() >= ABANDON_MS}><b>3 s</b>: past this, 53% of mobile visits are abandoned</span>
        </p>

        <p class="wy-verdict" aria-live="polite">{running() ? "Loading both versions in real time..." : verdict()}</p>
      </div>
    </div>
  );
}
