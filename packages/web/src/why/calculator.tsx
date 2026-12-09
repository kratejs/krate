import { createSignal, createMemo } from "@krate/runtime";

// Each scenario is one published result (see the sources list on the page).
const STUDIES = [
  { id: "retail", label: "Retail brands", uplift: 0.084, what: "8.4% more orders, measured across retail brands whose mobile site got 0.1 seconds faster.", source: 3 },
  { id: "vodafone", label: "Vodafone", uplift: 0.08, what: "8% more sales, measured by Vodafone after its main content appeared 31% sooner.", source: 4 },
  { id: "travel", label: "Travel brands", uplift: 0.101, what: "10.1% more bookings, measured across travel brands whose mobile site got 0.1 seconds faster.", source: 3 },
];

const whole = (n: number) => Math.round(n).toLocaleString("en-US");

export function Calculator() {
  const [visitors, setVisitors] = createSignal(50000);
  const [rate, setRate] = createSignal(2);
  const [value, setValue] = createSignal(60);
  const [studyId, setStudyId] = createSignal("retail");

  const study = createMemo(() => STUDIES.find((s) => s.id === studyId())!);
  const orders = createMemo(() => (visitors() * rate()) / 100);
  const extraOrders = createMemo(() => orders() * study().uplift);
  const extraMonth = createMemo(() => extraOrders() * value());
  const read = (set: (n: number) => void) => (e: Event) => {
    const n = Number((e.target as HTMLInputElement).value);
    set(Number.isFinite(n) && n >= 0 ? n : 0);
  };

  return (
    <div class="wy-calc">
      <div class="wy-calc-in">
        <label>
          <span>Visitors a month</span>
          <input type="number" inputMode="numeric" min="0" step="1000" value={visitors()} onInput={read(setVisitors)} />
        </label>
        <label>
          <span>Share who buy, %</span>
          <input type="number" inputMode="decimal" min="0" max="100" step="0.1" value={rate()} onInput={read(setRate)} />
        </label>
        <label>
          <span>Average order value</span>
          <input type="number" inputMode="decimal" min="0" step="1" value={value()} onInput={read(setValue)} />
        </label>
        <fieldset class="wy-pick">
          <legend>If your result matched</legend>
          <div class="wy-chips">
            {STUDIES.map((s) => (
              <button type="button" key={s.id} aria-pressed={studyId() === s.id ? "true" : "false"} onClick={() => setStudyId(s.id)}>{s.label}</button>
            ))}
          </div>
        </fieldset>
      </div>
      <div class="wy-calc-out" aria-live="polite">
        <p class="wy-calc-label">Extra revenue a year</p>
        <p class="wy-calc-figure">{whole(extraMonth() * 12)}</p>
        <dl class="wy-calc-lines">
          <div><dt>Orders a month today</dt><dd>{whole(orders())}</dd></div>
          <div><dt>Extra orders a month</dt><dd>{whole(extraOrders())}</dd></div>
          <div><dt>Extra revenue a month</dt><dd>{whole(extraMonth())}</dd></div>
        </dl>
        <p class="wy-calc-note">
          {study().what} <a href="#sources">Source {study().source}</a>. This applies one study's result to your numbers. It is an illustration, not a forecast.
        </p>
      </div>
    </div>
  );
}
