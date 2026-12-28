import { createSignal, createMemo } from "@krate/runtime";
import { Choice } from "./choice";
import { whole } from "./data";
import { STUDIES } from "./figures";

const OPTIONS = STUDIES.map((s) => ({ value: s.id, text: s.name }));

// The orders are 16 rows of 70 marks, filled from the bottom row up.
const ROWS = 16;
const COLUMNS = 70;
const CELLS = ROWS * COLUMNS;
function cells(from: number, to: number) {
  let d = "";
  for (let row = Math.floor(from / COLUMNS); row < ROWS && row * COLUMNS < to; row++) {
    const a = Math.max(from - row * COLUMNS, 0);
    const b = Math.min(to - row * COLUMNS, COLUMNS);
    if (b > a) d += `M${a * 20} ${(ROWS - 1 - row) * 25}H${b * 20}v25H${a * 20}z`;
  }
  return d;
}

// A number typed as text, so that no browser adds its own arrows. The arrow
// keys still step it.
function Field(props: { label: string; start: number; step: number; max?: number; onValue: (n: number) => void }) {
  const [text, setText] = createSignal(String(props.start));
  const set = (value: string) => {
    const clean = value.replace(/[^0-9.]/g, "").replace(/(\..*)\./g, "$1").slice(0, 9);
    const n = Number(clean);
    setText(clean);
    props.onValue(Number.isFinite(n) ? Math.min(n, props.max ?? Infinity) : 0);
    return clean;
  };
  return (
    <input
      type="text"
      inputMode="decimal"
      autoComplete="off"
      aria-label={props.label}
      value={props.start}
      style={"width: " + (Math.max(1, text().length) + 0.4) + "ch"}
      onInput={(e) => {
        const input = e.target as HTMLInputElement;
        const clean = set(input.value);
        if (clean !== input.value) input.value = clean;
      }}
      onKeyDown={(e) => {
        if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
        e.preventDefault();
        const next = Number(text()) + (e.key === "ArrowUp" ? props.step : -props.step);
        (e.target as HTMLInputElement).value = set(String(Math.max(0, Math.min(props.max ?? Infinity, Number(next.toFixed(2))))));
      }}
    />
  );
}

export function Calculator() {
  const [visitors, setVisitors] = createSignal(50000);
  const [rate, setRate] = createSignal(2);
  const [value, setValue] = createSignal(60);
  const [studyId, setStudyId] = createSignal("retail");

  const study = createMemo(() => STUDIES.find((s) => s.id === studyId())!);
  const orders = createMemo(() => (visitors() * Math.min(100, rate())) / 100);
  const extra = createMemo(() => orders() * study().uplift);
  // One mark is one order until the grid is full; then it stands for more.
  const each = createMemo(() => Math.max(1, (orders() + extra()) / CELLS));
  const now = createMemo(() => Math.round(orders() / each()));
  const then = createMemo(() => Math.min(CELLS, Math.round((orders() + extra()) / each())));

  return (
    <div class="wy-money">
      <p class="wy-sentence">
        Say <Field label="Visitors a month" start={50000} step={1000} onValue={setVisitors} /> people visit each month,{" "}
        <span class="wy-nb"><Field label="Percentage who buy" start={2} step={0.1} max={100} onValue={setRate} />%</span> of them buy, and an
        order is worth <span class="wy-nb">$<Field label="Order value in dollars" start={60} step={1} onValue={setValue} />.</span> If orders
        rose as they did for <span class="wy-nb"><Choice label="Study" value={studyId()} options={OPTIONS} onPick={setStudyId} />,</span> that would be
      </p>
      <div>
        <p class="wy-amount" aria-live="polite">${whole(extra() * value())}</p>
        <p class="wy-unit">more in sales each month</p>
        <svg class="wy-orders" viewBox="0 0 1400 400" role="img" aria-label={"Each mark is about " + whole(each()) + " orders a month. Blue marks are the extra ones."}>
          <defs>
            <pattern id="wy-cell" width="20" height="25" patternUnits="userSpaceOnUse"><rect x="2" y="2" width="15" height="20" rx="3" fill="#fff" /></pattern>
            <mask id="wy-cells"><rect width="1400" height="400" fill="url(#wy-cell)" /></mask>
          </defs>
          <g mask="url(#wy-cells)">
            <rect class="wy-cell-none" width="1400" height="400" />
            <path class="wy-cell-now" d={cells(0, now())} />
            <path class="wy-cell-more" d={cells(now(), then())} />
          </g>
        </svg>
        <p class="wy-orders-key"><span>{whole(orders())} orders now</span><b>{whole(extra())} more</b></p>
        <p class="wy-small">{study().what} <a href={study().url}>Read the study</a></p>
      </div>
    </div>
  );
}
