import { createSignal } from "@krate/runtime";

export function CopyButton(props: { text: string; label: string; class?: string }) {
  const [said, setSaid] = createSignal("");
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.text);
      setSaid("Copied");
    } catch {
      setSaid("Your browser blocked it");
    }
    setTimeout(() => setSaid(""), 1800);
  };
  return <button type="button" class={props.class} onClick={copy}><span aria-live="polite">{said() || props.label}</span></button>;
}
