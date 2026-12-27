import { createSignal, onCleanup, onMount } from "@krate/runtime";

// A choice that reads as part of a sentence: the chosen words are a button,
// and the button opens a list. Keys work as in a select: arrows, Home, End,
// a first letter, Enter or Space to choose, Escape to leave.
export function Choice(props: {
  label: string;
  value: string;
  options: { value: string; text: string }[];
  onPick: (value: string) => void;
}) {
  const [open, setOpen] = createSignal(false);
  // The option the keys are on, by index.
  const [mark, setMark] = createSignal(0);
  // The list hangs from the right edge where the window leaves no room.
  const [side, setSide] = createSignal("left");
  const id = "wy-" + props.label.toLowerCase().replace(/ /g, "-");
  let root: HTMLSpanElement | undefined;
  let button: HTMLButtonElement | undefined;

  const chosen = () => props.options.findIndex((o) => o.value === props.value);
  const show = () => {
    setMark(chosen());
    setSide(button!.getBoundingClientRect().left + 240 > document.documentElement.clientWidth ? "right" : "left");
    setOpen(true);
  };
  const pick = (index: number) => {
    setOpen(false);
    button!.focus();
    if (index !== chosen()) props.onPick(props.options[index].value);
  };
  const move = (index: number) => setMark(Math.max(0, Math.min(props.options.length - 1, index)));
  const keys = (e: KeyboardEvent) => {
    if (e.key === "Tab") {
      setOpen(false);
      return;
    }
    if (!open()) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        show();
      }
      return;
    }
    if (e.key === "Escape") setOpen(false);
    else if (e.key === "ArrowDown") move(mark() + 1);
    else if (e.key === "ArrowUp") move(mark() - 1);
    else if (e.key === "Home") move(0);
    else if (e.key === "End") move(props.options.length - 1);
    else if (e.key === "Enter" || e.key === " ") pick(mark());
    else if (e.key.length === 1) {
      const starts = (o: { text: string }) => o.text.replace(/^an? /, "").toLowerCase().startsWith(e.key.toLowerCase());
      const after = props.options.findIndex((o, i) => i > mark() && starts(o));
      const found = after !== -1 ? after : props.options.findIndex(starts);
      if (found !== -1) move(found);
    } else return;
    e.preventDefault();
  };

  onMount(() => {
    const outside = (e: Event) => {
      if (!root!.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    onCleanup(() => document.removeEventListener("pointerdown", outside));
  });

  return (
    <span class="wy-choice" ref={root}>
      <button
        type="button"
        ref={button}
        role="combobox"
        aria-haspopup="listbox"
        aria-label={props.label + ": " + props.options.find((o) => o.value === props.value)!.text}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={id}
        aria-activedescendant={open() ? id + "-" + mark() : ""}
        onClick={() => (open() ? setOpen(false) : show())}
        onKeyDown={keys}
      >
        {props.options.find((o) => o.value === props.value)!.text}
        <svg aria-hidden="true" viewBox="0 0 12 8"><path d="M1 1.5l5 5 5-5" /></svg>
      </button>
      <span class="wy-list" role="listbox" id={id} aria-label={props.label} data-open={open() ? "yes" : "no"} data-side={side()}>
        {props.options.map((o, i) => (
          <span
            key={o.value}
            role="option"
            id={id + "-" + i}
            aria-selected={o.value === props.value ? "true" : "false"}
            data-at={mark() === i ? "yes" : "no"}
            data-value={o.value}
            onPointerMove={() => setMark(i)}
            onClick={() => pick(i)}
          >
            {o.text}
            <svg aria-hidden="true" viewBox="0 0 12 10"><path d="M1 5l3.5 3.5L11 1.5" /></svg>
          </span>
        ))}
      </span>
    </span>
  );
}
