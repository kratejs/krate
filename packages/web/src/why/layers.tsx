import { createSignal, createMemo, onMount, onCleanup } from "@krate/runtime";
import { bytes, kilobytes } from "./data";
import { at } from "./figures";

const before = at("tailwind-blog", "next");
const after = at("tailwind-blog", "krate");
const sent = bytes("tailwind-blog", "next");
const sentNow = bytes("tailwind-blog", "krate");
const SIZES = [
  [sent.total - sent.js, sent.js],
  [sentNow.total - sentNow.js, sentNow.js],
];
const STEPS = [
  {
    name: "On Next.js",
    size: kilobytes(sent.total),
    text: "That is the whole page: the words and picture on top, and everything that came with them.",
  },
  {
    name: "Only the code",
    size: kilobytes(sent.js),
    text: "A phone has to download this code and then run it. While it runs, taps wait.",
  },
  {
    name: "On Krate",
    size: kilobytes(sentNow.total),
    text:
      "Krate does most of that work before the page is sent, and leaves out the code that did it. The code falls to " +
      kilobytes(sentNow.js) + ", and the phone is frozen for " + after.blockingMs + " ms instead of " + before.blockingMs + ".",
  },
];

// A slab seen from above one corner: its left side, right side and top.
const left = (y: number, h: number) => `M130 ${y}L600 ${y + 204}V${y + 204 + h}L130 ${y + h}Z`;
const right = (y: number, h: number) => `M1070 ${y}L600 ${y + 204}V${y + 204 + h}L1070 ${y + h}Z`;
const top = (y: number) => `M600 ${y - 204}L1070 ${y}L600 ${y + 204}L130 ${y}Z`;

const thick = (i: number, t: number) => (SIZES[0][i] * (1 - Math.max(0, t - 1)) + SIZES[1][i] * Math.max(0, t - 1)) / 1300;
const gapAt = (t: number) => 28 + (1 - Math.abs(t - 1)) * 54;
// Where each slab is, from the bottom up.
const shapeAt = (t: number) => ({
  other: thick(0, t),
  code: thick(1, t),
  otherY: 728 - thick(0, t),
  codeY: 728 - thick(0, t) - gapAt(t) - thick(1, t),
  pageY: 728 - thick(0, t) - thick(1, t) - gapAt(t) * 2,
});

// The blog's download taken apart as the reader scrolls. Every layer is as
// thick as its share of the bytes.
export function Layers() {
  const calm = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const [step, setStep] = createSignal(0);
  // Where the drawing is between the steps: 0, 1 and 2.
  const [pos, setPos] = createSignal(0);
  let track: HTMLDivElement | undefined;
  let stage: HTMLDivElement | undefined;
  let frame = 0;
  let picked = 0;

  const shape = createMemo(() => shapeAt(pos()));

  const go = (to: number) => {
    if (to === step()) return;
    setStep(to);
    cancelAnimationFrame(frame);
    if (calm) {
      setPos(to);
      return;
    }
    const from = pos();
    const start = performance.now();
    const tick = (now: number) => {
      const t = Math.min(1, Math.max(0, now - start) / 620);
      setPos(from + (to - from) * (1 - (1 - t) ** 3));
      if (t < 1) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
  };

  onMount(() => {
    let last = 0;
    const follow = () => {
      const box = track!.getBoundingClientRect();
      const room = box.height - stage!.offsetHeight;
      // On a low window the drawing does not stick, and the buttons remain.
      if (room < 100 || box.bottom < 0 || box.top > innerHeight) return;
      const to = Math.max(0, Math.min(2, Math.round(((60 - box.top) / room) * 2)));
      if (to === last) return;
      last = to;
      if (performance.now() - picked > 400) go(to);
    };
    addEventListener("scroll", follow, { passive: true });
    onCleanup(() => {
      removeEventListener("scroll", follow);
      cancelAnimationFrame(frame);
    });
  });

  return (
    <div class="wy-track" ref={track}>
      <div class="wy-stack" ref={stage}>
        <svg class="wy-layers" viewBox="60 0 1080 970" role="img" aria-label="The blog's download as stacked layers, each as thick as its size">
          <path d={left(shape().otherY, shape().other)} fill="#868c94" />
          <path d={right(shape().otherY, shape().other)} fill="#545c65" />
          <path d={top(shape().otherY)} fill="#c4c7cc" />
          <text transform={`matrix(1 .434 0 1 160 ${shape().otherY + 21 + shape().other * 0.56})`} fill="#111">{pos() < 1.6 ? "Fonts, styles, data" : ""}</text>
          <path d={left(shape().codeY, shape().code)} fill="#7caaff" />
          <path d={right(shape().codeY, shape().code)} fill="#4368ba" />
          <path d={top(shape().codeY)} fill="#b2cfff" />
          <text transform={`matrix(1 .434 0 1 160 ${shape().codeY + 21 + shape().code * 0.56})`} fill="#101f46">Code</text>
          <path d={left(shape().pageY, 13)} fill="#ccc7c1" />
          <path d={right(shape().pageY, 13)} fill="#888" />
          <path d={top(shape().pageY)} fill="#fffaf1" />
          <g transform={`matrix(1 .434 -1 .434 600 ${shape().pageY - 204})`} class="wy-layer-page">
            <text x="36" y="60" font-size="38">The journal</text>
            <path d="M36 86H434V302H36z" fill="#fed3a1" />
            <circle cx="277" cy="171" r="60" fill="#f97316" />
            <path d="M36 280L151 141 284 270 367 204 434 272V302H36z" fill="#83442c" />
            <path d="M36 246L198 285 434 234V302H36z" fill="#312524" />
            <text x="36" y="355" font-size="30">Out in the mountains</text>
            <path d="M36 380h380v6H36zM36 399h340v6H36zM36 418h300v6H36z" />
          </g>
        </svg>
        <div class="wy-readout">
          <h2>Most of what this blog sent to a phone was code.</h2>
          <div class="wy-steps" role="group" aria-label="What to show">
            {STEPS.map((s, i) => (
              <button
                type="button"
                key={s.name}
                aria-pressed={step() === i ? "true" : "false"}
                onClick={() => {
                  picked = performance.now();
                  go(i);
                }}
              >
                {s.name}
              </button>
            ))}
          </div>
          <p class="wy-size">{STEPS[step()].size}</p>
          <p class="wy-size-text">{STEPS[step()].text}</p>
        </div>
      </div>
    </div>
  );
}
