import './error-summary.css';
import { createEffect, createSignal, onCleanup, onMount } from '@krate/runtime';
import { useId } from 'react';
import type { NativeDivProps } from '../native';

export interface FormError {
  /** `id` or `name` of the field. Without it the message is not a link. */
  field?: string;
  message: string;
}

/** Messages per field, the shape most validation libraries flatten to. */
export type FormErrors = FormError[] | Record<string, string | string[] | null | undefined>;

/** Other attributes and events go on the summary element. */
export interface FormErrorSummaryProps extends NativeDivProps {
  /** Errors from the server or your own checks. */
  errors?: FormErrors | null;
  /** Heading. Default "There is a problem". */
  title?: string;
  /**
   * Also list the fields the browser finds invalid when the form is submitted,
   * instead of its bubble on the first one. Default true.
   */
  native?: boolean;
}

/** Both shapes as one list, without empty messages. */
export function listErrors(errors: FormErrors | null | undefined): FormError[] {
  if (!errors) return [];
  if (Array.isArray(errors)) return errors.filter((e) => e && e.message);
  return Object.keys(errors).flatMap((field) => {
    const value = errors[field];
    return (Array.isArray(value) ? value : [value]).filter(Boolean).map((message) => ({ field, message: message as string }));
  });
}

type Control = HTMLInputElement;

function labelOf(control: Control): string {
  const label = control.labels && control.labels[0];
  const text = label ? (label.querySelector('.krate-form-field-text') || label).textContent : control.getAttribute('aria-label');
  return (text || '').replace(/\s*\*\s*$/, '').trim();
}

function findField(form: HTMLFormElement | null, field: string): HTMLElement | null {
  const byName = form && form.elements.namedItem(field);
  if (byName) return byName instanceof RadioNodeList ? (byName[0] as HTMLElement) : (byName as HTMLElement);
  return document.getElementById(field);
}

/**
 * Lists what is wrong with a form, each entry a link to its field, and takes the
 * focus after a failed submit. Put it at the top of the `Form`. Errors known
 * when the page is rendered are in the HTML and their links work without
 * JavaScript when the field's `id` is its name.
 */
export function FormErrorSummary(props: FormErrorSummaryProps) {
  const { title, native, errors: _errors, class: cls, className, ...rest } = props;
  const titleId = useId();
  const [found, setFound] = createSignal<FormError[]>([]);
  let root: HTMLElement | null = null;

  const all = (own: FormErrors | null | undefined, browser: FormError[]) => (browser.length ? browser : listErrors(own));

  function focus() {
    requestAnimationFrame(() => {
      const box = root && (root.querySelector('.krate-error-summary') as HTMLElement | null);
      if (box) box.focus();
    });
  }

  function go(e: any) {
    const field = (e.currentTarget as HTMLElement).getAttribute('data-field');
    const target = field && findField(root && root.closest('form'), field);
    if (!target) return;
    e.preventDefault();
    const labels = (target as Control).labels;
    ((labels && labels[0]) || target).scrollIntoView({ block: 'center' });
    target.focus({ preventScroll: true });
  }

  // A new set of errors is the result of a submit.
  createEffect(() => {
    if (listErrors(props.errors).length) {
      setFound([]);
      focus();
    }
  });

  onMount(() => {
    const form = root && root.closest('form');
    if (!form || native === false) return;
    let batch: Control[] = [];
    const onInvalid = (e: Event) => {
      const control = e.target as Control;
      // Replaces the browser's bubble.
      e.preventDefault();
      control.setAttribute('aria-invalid', 'true');
      if (!batch.length) {
        setTimeout(() => {
          const names = new Set<string>();
          const list: FormError[] = [];
          for (const c of batch) {
            const field = c.type === 'radio' ? c.name : c.id || c.name;
            if (field && names.has(field)) continue;
            names.add(field);
            const label = labelOf(c);
            list.push({ field, message: (label ? label + ': ' : '') + c.validationMessage });
          }
          batch = [];
          setFound(list);
          focus();
        }, 0);
      }
      batch.push(control);
    };
    const onInput = (e: Event) => {
      const control = e.target as Control;
      if (control.getAttribute && control.getAttribute('aria-invalid') === 'true' && control.validity && control.validity.valid) control.removeAttribute('aria-invalid');
    };
    const clear = () => setFound([]);
    form.addEventListener('invalid', onInvalid, true);
    form.addEventListener('input', onInput);
    form.addEventListener('submit', clear);
    form.addEventListener('reset', clear);
    onCleanup(() => {
      form.removeEventListener('invalid', onInvalid, true);
      form.removeEventListener('input', onInput);
      form.removeEventListener('submit', clear);
      form.removeEventListener('reset', clear);
    });
  });

  return (
    <div class="krate-error-summary-slot" ref={(el: Element) => { root = el as HTMLElement; }}>
      {all(props.errors, found()).length > 0 ? (
        <div {...rest} class={"krate-error-summary" + (cls ? " " + cls : "") + (className ? " " + className : "")} role="group" tabIndex={-1} aria-labelledby={titleId}>
          <p class="krate-error-summary-title" id={titleId}>{title || "There is a problem"}</p>
          <ul class="krate-error-summary-list">
            {all(props.errors, found()).map((error) => (
              <li>{error.field ? <a href={"#" + error.field} data-field={error.field} onClick={go}>{error.message}</a> : error.message}</li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
