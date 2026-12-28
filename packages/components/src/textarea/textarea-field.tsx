import './textarea-field.css';
import '../visually-hidden/visually-hidden.css';
import { createEffect, createSignal, onCleanup, onMount } from '@krate/runtime';
import { useId } from 'react';
import type { TextareaProps } from './textarea';

function leftText(left: number, max: number): string {
  return left + " of " + max + " characters left";
}

/** The textarea that grows or counts. Rendered by `Textarea`. */
export function TextareaField(props: TextareaProps) {
  const { rows, autoGrow, maxRows, showCount, countText, onInput, style, class: cls, className, ...rest } = props;
  const describedBy = props["aria-describedby"];
  const countId = useId();
  const max = Number(props.maxLength || props.maxlength || 0);
  const say = countText || leftText;
  const lengthOf = (v: unknown) => (v === undefined || v === null ? 0 : String(v).length);
  // Null until the user acts: a signal that starts from a prop would start
  // again whenever a prop changes.
  const [typed, setTyped] = createSignal<number | null>(null);
  const [status, setStatus] = createSignal("");
  let root: HTMLElement | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function count(): number {
    const n = typed();
    return n === null ? lengthOf(props.value !== undefined ? props.value : props.defaultValue) : n;
  }

  function field(): HTMLTextAreaElement | null {
    return root ? root.querySelector("textarea") : null;
  }

  // Counts the text and, without field-sizing, fits the height to it.
  function sync() {
    const el = field();
    if (!el) return;
    setTyped(el.value.length);
    if (!autoGrow || CSS.supports("field-sizing", "content")) return;
    el.style.height = "auto";
    el.style.height = el.scrollHeight + el.offsetHeight - el.clientHeight + "px";
  }

  function handleInput(e: any) {
    if (onInput) onInput(e);
    sync();
    if (!showCount || !max) return;
    clearTimeout(timer);
    timer = setTimeout(() => setStatus(say(max - count(), max)), 1000);
  }

  // A value set from outside (a cleared draft, for example).
  createEffect(() => {
    const value = props.value;
    if (value !== undefined) queueMicrotask(sync);
  });

  onMount(() => {
    // The browser may have restored text the HTML does not have.
    sync();
    const later = () => setTimeout(sync, 0);
    const form = field()?.form;
    if (form) form.addEventListener("reset", later);
    onCleanup(() => {
      clearTimeout(timer);
      if (form) form.removeEventListener("reset", later);
    });
  });

  const limits = autoGrow ? "--krate-rows:" + (rows || 3) + (maxRows ? ";--krate-max-rows:" + maxRows : "") : undefined;

  return (
    <div class="krate-textarea-field" style={limits} ref={(el: Element) => { root = el as HTMLElement; }}>
      <textarea
        {...rest}
        style={style}
        class={"krate-textarea" + (autoGrow ? " krate-textarea-grow" : "") + (cls ? " " + cls : "") + (className ? " " + className : "")}
        rows={rows || 3}
        aria-describedby={showCount && max ? (describedBy ? describedBy + " " : "") + countId : describedBy}
        onInput={handleInput}
      />
      {showCount ? <div class="krate-textarea-count" aria-hidden="true">{count()}{max ? " / " + max : ""}</div> : null}
      {showCount && max ? <span class="krate-visually-hidden" id={countId}>{say(max, max)}</span> : null}
      {showCount && max ? <span class="krate-visually-hidden" role="status">{status()}</span> : null}
    </div>
  );
}
