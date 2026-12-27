// A select that reads as part of a sentence. The words are ordinary text, so
// the line breaks around them; the real select lies on top, unseen, and keeps
// the keyboard, the screen reader and the phone's own picker working.
export function Choice(props: {
  label: string;
  value: string;
  options: { value: string; text: string }[];
  onPick: (value: string) => void;
}) {
  return (
    <span class="wy-choice">
      <span aria-hidden="true">{props.options.find((o) => o.value === props.value)!.text}</span>
      <svg aria-hidden="true" viewBox="0 0 12 8"><path d="M1 1.5l5 5 5-5" /></svg>
      <select aria-label={props.label} onChange={(e) => props.onPick((e.target as HTMLSelectElement).value)}>
        {props.options.map((o) => (
          <option key={o.value} value={o.value} selected={o.value === props.value}>{o.text}</option>
        ))}
      </select>
    </span>
  );
}
