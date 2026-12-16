import { createSignal, createMemo, Show, For } from "@krate/runtime";

const [theme, setTheme] = createSignal("light");

function Toggle() {
  const [on, setOn] = createSignal(false);
  const label = createMemo(() => (on() ? "On" : "Off"));
  return (
    <button class={theme()} onClick={() => setOn(!on())}>
      {label()}
      <Show when={on()} fallback={<i>off</i>}>
        <b>on</b>
      </Show>
    </button>
  );
}

export default function Page() {
  const [items, setItems] = createSignal([{ id: 1, n: "a" }, { id: 2, n: "b" }]);
  const fixed = [1, 2];
  return (
    <section>
      <Toggle />
      <For each={items()}>{(it, i) => <p key={it.id}>{i}:{it.n}</p>}</For>
      <For each={fixed}>{(x) => <span>{x}</span>}</For>
      <Show when={fixed.length > 1}><em>static show</em></Show>
    </section>
  );
}
