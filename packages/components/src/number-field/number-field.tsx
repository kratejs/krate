import './number-field.css';
import { createSignal, onCleanup, onMount } from '@krate/runtime';
import type { NativeInputProps } from '../native';
import { clamp, numberFormat, stepBy, type NumberFormat } from './number-format';

/** Other attributes and events go on the input. */
export interface NumberFieldProps extends Omit<NativeInputProps, 'value' | 'defaultValue' | 'min' | 'max' | 'step' | 'onChange' | 'type'> {
  /** Controlled value; null is an empty field. */
  value?: number | null;
  defaultValue?: number;
  min?: number;
  max?: number;
  /** Default 1. Page Up and Page Down take ten. */
  step?: number;
  /** Language of the number. Default: the page's `lang`. */
  locale?: string;
  /** `Intl.NumberFormat` options, such as `{ style: 'currency', currency: 'EUR' }`. */
  formatOptions?: Intl.NumberFormatOptions;
  /** Accessible name. Not needed when a `<Label htmlFor>` points at `id`. */
  label?: string;
  /** Runs when a value is settled: a step, Enter, or leaving the field. */
  onValueChange?: (value: number | null) => void;
  /** Names of the two buttons. */
  decreaseLabel?: string;
  increaseLabel?: string;
}

/**
 * Number input with step buttons that shows numbers the way the locale writes
 * them: a spin button. The form gets the plain number (1234.5) under `name`. Before
 * the script runs, and without it, it is a native number input.
 *
 * Keyboard: Up and Down step, Page Up and Page Down take ten steps, Home and End
 * go to `min` and `max` where they are set.
 */
export function NumberField(props: NumberFieldProps) {
  const { value: controlled, defaultValue, min, max, step, locale, formatOptions, label, onValueChange, decreaseLabel, increaseLabel, name, form, disabled, readOnly, readonly, onInput, onKeyDown, onBlur, class: cls, className, ...rest } = props;
  const range = { min, max, step };
  const locked = disabled || readOnly || readonly;
  // Undefined until the user acts: a signal that starts from a prop would start
  // again whenever a prop changes.
  const [own, setOwn] = createSignal<number | null | undefined>(undefined);
  // What is being typed, until it is settled.
  const [draft, setDraft] = createSignal<string | null>(null);
  // False in the HTML: the native number input, which submits by itself.
  const [ready, setReady] = createSignal(false);
  let format: NumberFormat | null = null;
  let root: HTMLElement | null = null;
  let hold: ReturnType<typeof setTimeout> | undefined;

  const show = (v: number | null) => (v === null ? '' : ready() && format ? format.format(v) : String(v));

  function value(): number | null {
    if (controlled !== undefined) return controlled;
    const v = own();
    return v !== undefined ? v : defaultValue === undefined ? null : defaultValue;
  }

  function text(): string {
    const typing = draft();
    return typing === null ? show(value()) : typing;
  }

  function settle(next: number | null) {
    const changed = next !== value();
    setOwn(next);
    setDraft(null);
    if (!changed) return;
    if (onValueChange) onValueChange(next);
    const hidden = root && (root.querySelector('input[type="hidden"]') as HTMLInputElement | null);
    if (hidden) {
      hidden.value = next === null ? '' : String(next);
      hidden.dispatchEvent(new Event('input', { bubbles: true }));
      hidden.dispatchEvent(new Event('change', { bubbles: true }));
    }
  }

  // What the text says now, or the last value when it is no number.
  function typed(): number | null {
    const typing = draft();
    if (typing === null) return value();
    if (!typing.trim()) return null;
    const v = format ? format.parse(typing) : Number(typing);
    return v === null || Number.isNaN(v) ? value() : clamp(v, range);
  }

  function move(count: number) {
    if (!locked) settle(stepBy(typed(), count, range));
  }

  function handleKeyDown(e: any) {
    if (onKeyDown) onKeyDown(e);
    if (e.defaultPrevented || locked || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === 'Enter') {
      // The form is submitted with what is typed.
      settle(typed());
      return;
    }
    if (e.key === 'ArrowUp') move(1);
    else if (e.key === 'ArrowDown') move(-1);
    else if (e.key === 'PageUp') move(10);
    else if (e.key === 'PageDown') move(-10);
    else if (e.key === 'Home' && min !== undefined && !e.shiftKey) settle(min);
    else if (e.key === 'End' && max !== undefined && !e.shiftKey) settle(max);
    else return;
    e.preventDefault();
  }

  function handleBlur(e: any) {
    settle(typed());
    if (onBlur) onBlur(e);
  }

  // Holding a button repeats, slowly at first.
  function press(count: number) {
    move(count);
    const again = () => {
      move(count);
      hold = setTimeout(again, 60);
    };
    clearTimeout(hold);
    hold = setTimeout(again, 400);
  }

  function release() {
    clearTimeout(hold);
  }

  onMount(() => {
    // Text the visitor typed before the script ran.
    const native = root && (root.querySelector('.krate-number-input') as HTMLInputElement | null);
    if (native && native.value !== '' && Number(native.value) !== value() && !Number.isNaN(Number(native.value))) setOwn(clamp(Number(native.value), range));
    format = numberFormat(locale || document.documentElement.lang || undefined, formatOptions);
    setReady(true);
    const owner = native && native.form;
    const reset = () => {
      setOwn(undefined);
      setDraft(null);
    };
    if (owner) owner.addEventListener('reset', reset);
    window.addEventListener('pointerup', release);
    window.addEventListener('pointercancel', release);
    onCleanup(() => {
      release();
      if (owner) owner.removeEventListener('reset', reset);
      window.removeEventListener('pointerup', release);
      window.removeEventListener('pointercancel', release);
    });
  });

  // Out of the tab order: the arrow keys do the same in the field.
  return (
    <div class={"krate-number-field" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-disabled={disabled ? "true" : undefined} ref={(el: Element) => { root = el as HTMLElement; }}>
      <button class="krate-number-step" type="button" tabIndex={-1} aria-label={decreaseLabel || "Decrease"} disabled={locked || (value() !== null && min !== undefined && value()! <= min)} onPointerDown={(e: any) => { e.preventDefault(); press(-1); }} onClick={(e: any) => { if (!e.detail) move(-1); }}>
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M5 12h14" /></svg>
      </button>
      <input
        aria-label={label}
        autoComplete="off"
        inputMode={step !== undefined && step % 1 !== 0 ? "decimal" : min !== undefined && min >= 0 ? "numeric" : undefined}
        {...rest}
        class="krate-number-input"
        type={ready() ? "text" : "number"}
        name={ready() ? undefined : name}
        form={form}
        min={ready() ? undefined : min}
        max={ready() ? undefined : max}
        step={ready() ? undefined : step}
        role={ready() ? "spinbutton" : undefined}
        aria-valuenow={ready() && value() !== null ? value()! : undefined}
        aria-valuetext={ready() ? (value() === null ? undefined : show(value())) : undefined}
        aria-valuemin={ready() ? min : undefined}
        aria-valuemax={ready() ? max : undefined}
        disabled={disabled}
        readOnly={readOnly || readonly}
        value={text()}
        onInput={(e: any) => { setDraft(e.target.value); if (onInput) onInput(e); }}
        onKeyDown={handleKeyDown}
        onBlur={handleBlur}
      />
      {ready() && name ? <input type="hidden" name={name} form={form} disabled={disabled} value={value() === null ? "" : String(value())} /> : null}
      <button class="krate-number-step" type="button" tabIndex={-1} aria-label={increaseLabel || "Increase"} disabled={locked || (value() !== null && max !== undefined && value()! >= max)} onPointerDown={(e: any) => { e.preventDefault(); press(1); }} onClick={(e: any) => { if (!e.detail) move(1); }}>
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M5 12h14M12 5v14" /></svg>
      </button>
    </div>
  );
}
