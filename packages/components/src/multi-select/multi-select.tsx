import '../select/select.css';
import '../visually-hidden/visually-hidden.css';
import './multi-select.css';
import { createSignal, onCleanup, onMount } from '@krate/runtime';
import { useId } from 'react';
import type { NativeInputProps } from '../native';
import type { SelectOption } from '../select/native-select';

export interface MultiSelectTexts {
  remove?: (label: string) => string;
  selected?: string;
  empty?: string;
  /** Heard after a change. */
  added?: (label: string, count: number) => string;
  removed?: (label: string, count: number) => string;
}

/** Other attributes and events go on the text input. */
export interface MultiSelectProps extends Omit<NativeInputProps, 'value' | 'defaultValue' | 'onChange' | 'type' | 'multiple'> {
  options: SelectOption[];
  /** Values chosen at first. The component owns the choice afterwards. */
  defaultValue?: string[];
  /** Submits one entry per chosen value under this name in a form. */
  name?: string;
  /** Accessible name. Not needed when a `<Label htmlFor>` points at `id`. */
  label?: string;
  placeholder?: string;
  /** Largest number of values. */
  max?: number;
  onValueChange?: (values: string[]) => void;
  texts?: MultiSelectTexts;
}

const EMPTY: string[] = [];

/**
 * Searchable select for several values, shown as tags that can be removed: a
 * combobox with a multi-selectable listbox.
 *
 * Keyboard: typing or the arrow keys open the list; Up and Down move, Enter adds
 * or removes the option, Escape closes, Tab leaves. Backspace in an empty field
 * removes the last tag. Left at the start of the field moves to the tags, where
 * Left, Right, Home and End move, and Delete, Backspace, Enter and Space remove.
 */
export function MultiSelect(props: MultiSelectProps) {
  const { options, defaultValue, name, label, placeholder, max, onValueChange, texts, required, disabled, form, onInput, onKeyDown, class: cls, className, ...rest } = props;
  const uid = useId();
  const t = texts || {};
  // Null until the user acts: a signal that starts from a prop would start
  // again whenever a prop changes.
  const [picked, setPicked] = createSignal<string[] | null>(null);
  const [query, setQuery] = createSignal('');
  const [open, setOpen] = createSignal(false);
  const [active, setActive] = createSignal(-1);
  const [status, setStatus] = createSignal('');
  let root: HTMLElement | null = null;

  function values(): string[] {
    return picked() || defaultValue || EMPTY;
  }

  function labelOf(value: string): string {
    const o = options.find((x) => x.value === value);
    return (o && o.label) || value;
  }

  function matches(o: SelectOption, q: string): boolean {
    return (o.label || o.value).toLowerCase().includes(q.toLowerCase());
  }

  function shown(): SelectOption[] {
    return options.filter((o) => matches(o, query()));
  }

  const field = () => root && (root.querySelector('.krate-multi-select-input') as HTMLInputElement | null);
  const tags = () => (root ? (Array.from(root.querySelectorAll('.krate-multi-select-remove')) as HTMLElement[]) : []);

  // Next enabled option from `from` in direction `dir` (+1/-1), wrapping.
  function step(from: number, dir: number): number {
    const list = shown();
    let i = from;
    for (let n = 0; n < list.length; n++) {
      i = (i + dir + list.length) % list.length;
      if (!list[i].disabled) return i;
    }
    return -1;
  }

  function reveal() {
    requestAnimationFrame(() => {
      const el = root && root.querySelector('[data-active="true"]');
      if (el) el.scrollIntoView({ block: 'nearest' });
    });
  }

  function show() {
    if (disabled || open()) return;
    setActive(-1);
    setOpen(true);
  }

  function hide() {
    setOpen(false);
    setActive(-1);
  }

  function commit(next: string[], message: string) {
    setPicked(next);
    setStatus(message);
    if (onValueChange) onValueChange(next);
    // Lets a form's own listeners notice the change once the inputs have it.
    queueMicrotask(() => {
      if (!root) return;
      root.dispatchEvent(new Event('input', { bubbles: true }));
      root.dispatchEvent(new Event('change', { bubbles: true }));
    });
  }

  function remove(value: string) {
    const next = values().filter((v) => v !== value);
    const text = labelOf(value);
    commit(next, t.removed ? t.removed(text, next.length) : text + ' removed, ' + next.length + ' selected');
  }

  function toggle(o: SelectOption) {
    if (o.disabled) return;
    if (values().includes(o.value)) {
      remove(o.value);
    } else if (!max || values().length < max) {
      const next = values().concat(o.value);
      const text = o.label || o.value;
      commit(next, t.added ? t.added(text, next.length) : text + ' added, ' + next.length + ' selected');
    }
    if (query()) {
      setQuery('');
      setActive(-1);
    }
  }

  function handleInput(e: any) {
    if (onInput) onInput(e);
    setQuery(e.target.value);
    setOpen(true);
    setActive(e.target.value ? step(-1, 1) : -1);
  }

  function handleKeyDown(e: any) {
    if (onKeyDown) onKeyDown(e);
    if (e.defaultPrevented || e.isComposing) return;
    const input = e.target as HTMLInputElement;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const dir = e.key === 'ArrowDown' ? 1 : -1;
      show();
      setActive(step(active() < 0 && dir < 0 ? 0 : active(), dir));
      reveal();
    } else if (e.key === 'Enter') {
      const o = open() ? shown()[active()] : undefined;
      // Without an active option Enter submits the form, as in any field.
      if (o) {
        e.preventDefault();
        toggle(o);
      } else if (open()) {
        e.preventDefault();
        hide();
      }
    } else if (e.key === 'Escape') {
      if (open() || query()) {
        e.preventDefault();
        hide();
        setQuery('');
      }
    } else if (e.key === 'Backspace' && !input.value && values().length) {
      e.preventDefault();
      remove(values()[values().length - 1]);
    } else if (e.key === back(input) && !input.selectionStart && !input.selectionEnd && values().length) {
      e.preventDefault();
      hide();
      const list = tags();
      list[list.length - 1].focus();
    }
  }

  // The arrow key that points to the start of the line.
  function back(el: Element): string {
    return getComputedStyle(el).direction === 'rtl' ? 'ArrowRight' : 'ArrowLeft';
  }

  function handleTagKey(e: any) {
    const list = tags();
    const at = list.indexOf(e.currentTarget as HTMLElement);
    const prev = back(e.currentTarget as Element);
    const next = prev === 'ArrowLeft' ? 'ArrowRight' : 'ArrowLeft';
    let to: HTMLElement | null | undefined;
    if (e.key === prev) to = list[Math.max(0, at - 1)];
    else if (e.key === next) to = list[at + 1] || field();
    else if (e.key === 'Home') to = list[0];
    else if (e.key === 'End') to = field();
    else if (e.key === 'Delete' || e.key === 'Backspace') {
      e.preventDefault();
      removeAt(at);
      return;
    } else return;
    e.preventDefault();
    if (to) to.focus();
  }

  function removeAt(at: number) {
    remove(values()[at]);
    requestAnimationFrame(() => {
      const list = tags();
      const to = list[Math.min(at, list.length - 1)] || field();
      if (to) to.focus();
    });
  }

  // onBlur is focusout in Krate, so it also sees focus leaving a descendant.
  function handleBlur(e: any) {
    if (root && e.relatedTarget && root.contains(e.relatedTarget as Node)) return;
    hide();
    setQuery('');
  }

  // A press anywhere in the box that is not on a tag goes to the field.
  function handlePress(e: any) {
    const target = e.target as Element;
    if (target.closest('.krate-multi-select-input, .krate-multi-select-remove')) return;
    e.preventDefault();
    const input = field();
    if (input) input.focus();
    show();
  }

  onMount(() => {
    const input = field();
    const owner = input && input.form;
    const reset = () => {
      setPicked(null);
      setQuery('');
      setStatus('');
    };
    if (owner) owner.addEventListener('reset', reset);
    onCleanup(() => {
      if (owner) owner.removeEventListener('reset', reset);
    });
  });

  return (
    <div class={"krate-multi-select" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-disabled={disabled ? "true" : undefined} ref={(el: Element) => { root = el as HTMLElement; }} onBlur={handleBlur}>
      {name ? values().map((v) => <input key={v} type="hidden" name={name} value={v} form={form} disabled={disabled} />) : null}
      <div class="krate-multi-select-box" onMouseDown={handlePress}>
        <ul class="krate-multi-select-tags" role="list" aria-label={t.selected || "Selected"}>
          {values().map((v, i) => (
            <li key={v} class="krate-multi-select-tag">
              <span>{labelOf(v)}</span>
              <button class="krate-multi-select-remove" type="button" tabIndex={-1} disabled={disabled} aria-label={t.remove ? t.remove(labelOf(v)) : "Remove " + labelOf(v)} onClick={() => removeAt(i)} onKeyDown={handleTagKey}>×</button>
            </li>
          ))}
        </ul>
        <input
          aria-label={label}
          autoComplete="off"
          {...rest}
          class="krate-multi-select-input"
          type="text"
          role="combobox"
          aria-expanded={open() ? "true" : "false"}
          aria-controls={uid + "-list"}
          aria-autocomplete="list"
          aria-activedescendant={open() && active() >= 0 ? uid + "-opt-" + active() : undefined}
          placeholder={values().length ? undefined : placeholder}
          required={required && !values().length}
          disabled={disabled}
          form={form}
          value={query()}
          onInput={handleInput}
          onKeyDown={handleKeyDown}
          onClick={show}
        />
      </div>
      <div class="krate-select-content" hidden={!open()} onMouseDown={(e: any) => e.preventDefault()}>
        <div class="krate-select-viewport" role="listbox" aria-multiselectable="true" id={uid + "-list"} aria-label={label || t.selected || "Options"}>
          {options.filter((o) => matches(o, query())).map((o, i) => (
            <div
              key={o.value}
              id={uid + "-opt-" + i}
              class={"krate-select-item" + (values().includes(o.value) ? " krate-select-item-selected" : "") + (o.disabled ? " krate-select-item-disabled" : "") + (i === active() ? " krate-select-item-active" : "")}
              role="option"
              data-active={i === active() ? "true" : undefined}
              aria-selected={values().includes(o.value) ? "true" : "false"}
              aria-disabled={o.disabled || (max && values().length >= max && !values().includes(o.value)) ? "true" : undefined}
              onClick={() => toggle(o)}
            >
              <span class="krate-select-item-text">{o.label || o.value}</span>
              {values().includes(o.value) ? (
                <svg class="krate-select-item-indicator" aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12 5 5L20 7" /></svg>
              ) : null}
            </div>
          ))}
        </div>
        {options.filter((o) => matches(o, query())).length === 0 ? <div class="krate-select-empty">{t.empty || "No results."}</div> : null}
      </div>
      <span class="krate-visually-hidden" role="status">{open() && query() && options.filter((o) => matches(o, query())).length === 0 ? t.empty || "No results." : status()}</span>
    </div>
  );
}
