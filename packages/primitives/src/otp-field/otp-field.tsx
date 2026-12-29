import './otp-field.css';
import { createContext, createEffect, Slot } from '@krate/runtime';
import type { NativeDivProps, NativeInputProps } from '../native';
import { composeRefs, createControllableState, type Direction, type Orientation } from '../foundation/core';

export type OTPValidationType = 'numeric' | 'alpha' | 'alphanumeric' | 'none';

interface OTPContextValue {
  value: () => string;
  setValue: (next: string) => void;
  disabled?: boolean;
  label: string;
  validationType: OTPValidationType;
  sanitizeValue?: (val: string) => string;
  autoSubmit?: boolean;
  onInvalid?: (char: string) => void;
  onComplete?: (val: string) => void;
  nextIndex: () => number;
  rootRef: { current: HTMLElement | null };
  handleInput: (e: Event) => void;
  handleKeyDown: (e: Event) => void;
  handleFocus: (e: Event) => void;
}

const OTPCtx = createContext<OTPContextValue | null>(null);

function sanitize(raw: string, type: OTPValidationType, custom?: (v: string) => string): string {
  if (custom) return custom(raw);
  if (type === 'numeric') return raw.replace(/[^0-9]/g, '');
  if (type === 'alpha') return raw.replace(/[^a-zA-Z]/g, '');
  if (type === 'alphanumeric') return raw.replace(/[^0-9a-zA-Z]/g, '');
  return raw;
}

/** Other attributes and events go on the group around the boxes. */
export interface OTPFieldProps extends Omit<NativeDivProps, 'onInvalid'> {
  asChild?: boolean;
  length?: number;
  /** Controlled value. */
  value?: string;
  /** Uncontrolled initial code. */
  defaultValue?: string;
  /** Submits the full code under this name when the field is inside a form. */
  name?: string;
  onValueChange?: (value: string) => void;
  disabled?: boolean;
  /** Accessible name for the group; each digit is named "<label> digit N of M". */
  label?: string;
  autoFocus?: boolean;
  /** Auto-submit the enclosing form when all digits are entered. */
  autoSubmit?: boolean;
  /** Character validation preset. Defaults to "alphanumeric" for backwards compatibility. */
  validationType?: OTPValidationType;
  /** Custom sanitizer applied to typed and pasted text. */
  sanitizeValue?: (value: string) => string;
  orientation?: Orientation;
  dir?: Direction;
  onComplete?: (value: string) => void;
  onInvalid?: (char: string) => void;
  children?: any;
}

/**
 * One-time-code input: supports both the `<OTPField length={6} />` shorthand
 * and the composable `<OneTimePasswordField.Root>` + `<OneTimePasswordField.Input>`
 * + `<OneTimePasswordField.HiddenInput>` tree.
 */
export function OTPField(props: OTPFieldProps) {
  const {
    asChild,
    length: count,
    value: controlled,
    defaultValue,
    name,
    onValueChange,
    disabled,
    label = "Verification code",
    autoFocus,
    autoSubmit,
    validationType = 'alphanumeric',
    sanitizeValue,
    orientation = 'horizontal',
    dir,
    onComplete,
    onInvalid,
    class: cls,
    className,
    ref,
    ...rest
  } = props;
  const length = count || 6;
  const rootRef = { current: null as HTMLElement | null };
  const [val, setVal] = createControllableState(
    () => (controlled !== undefined && onValueChange ? controlled : undefined),
    sanitize(controlled ?? defaultValue ?? "", validationType, sanitizeValue).slice(0, length),
    onValueChange,
  );
  const initial = sanitize(controlled ?? defaultValue ?? "", validationType, sanitizeValue).slice(0, length).split("");
  let indexCounter = 0;

  function boxes(target: EventTarget | null): HTMLInputElement[] {
    const root = (target as HTMLElement | null)?.closest?.("[data-krate-otp-field]") || rootRef.current;
    return root ? (Array.prototype.slice.call(root.querySelectorAll(".krate-otp-field-input")) as HTMLInputElement[]) : [];
  }

  function sync(target: EventTarget | null) {
    const inputs = boxes(target);
    const full = inputs.map((el) => el.value).join("");
    inputs.forEach((el) => el.setAttribute("data-prev", el.value));
    const root = (target as HTMLElement | null)?.closest?.("[data-krate-otp-field]") || rootRef.current;
    const hidden = root ? (root.querySelector("input[data-otp-value]") as HTMLInputElement | null) : null;
    if (hidden) hidden.value = full;
    setVal(full);
    if (full.length === inputs.length && inputs.length > 0) {
      onComplete?.(full);
      if (autoSubmit) {
        const form = root?.closest('form');
        form?.requestSubmit?.();
      }
    }
  }

  createEffect(() => {
    if (controlled === undefined || !onValueChange || !rootRef.current) return;
    const chars = sanitize(controlled, validationType, sanitizeValue).split("");
    const inputs = boxes(rootRef.current);
    for (let i = 0; i < inputs.length; i++) {
      inputs[i].value = chars[i] || "";
      inputs[i].setAttribute("data-prev", chars[i] || "");
    }
  });

  function fill(target: EventTarget | null, start: number, chars: string[]) {
    const inputs = boxes(target);
    for (let i = 0; i < chars.length && start + i < inputs.length; i++) {
      inputs[start + i].value = chars[i];
    }
    const next = Math.min(start + chars.length, inputs.length - 1);
    if (inputs[next]) inputs[next].focus();
  }

  function handleInput(e: Event) {
    const target = e.target as HTMLInputElement;
    const index = Number(target.getAttribute("data-otp-index"));
    const ie = e as InputEvent;
    let chars: string[];
    if (ie.inputType === "insertText" && ie.data && ie.data.length === 1) {
      const cleaned = sanitize(ie.data, validationType, sanitizeValue);
      if (!cleaned) onInvalid?.(ie.data);
      chars = cleaned ? [cleaned[0]] : [];
    } else {
      chars = sanitize(target.value, validationType, sanitizeValue).split("");
    }
    if (chars.length === 0) {
      const cleared = ie.inputType !== "insertText" && ie.inputType !== "insertReplacementText";
      target.value = cleared ? "" : target.getAttribute("data-prev") || "";
    } else {
      fill(target, index, chars);
    }
    sync(target);
  }

  function handleKeyDown(e: Event) {
    const ke = e as KeyboardEvent;
    const target = ke.target as HTMLInputElement;
    const index = Number(target.getAttribute("data-otp-index"));
    const inputs = boxes(target);
    const prevKey = orientation === 'vertical' ? 'ArrowUp' : dir === 'rtl' ? 'ArrowRight' : 'ArrowLeft';
    const nextKey = orientation === 'vertical' ? 'ArrowDown' : dir === 'rtl' ? 'ArrowLeft' : 'ArrowRight';
    if (ke.key === "Backspace") {
      if (target.value === "" && index > 0) {
        ke.preventDefault();
        inputs[index - 1].value = "";
        inputs[index - 1].focus();
        sync(target);
      }
    } else if (ke.key === prevKey && index > 0) {
      ke.preventDefault();
      inputs[index - 1].focus();
    } else if (ke.key === nextKey && index < inputs.length - 1) {
      ke.preventDefault();
      inputs[index + 1].focus();
    } else if (ke.key === "Home" && inputs[0]) {
      ke.preventDefault();
      inputs[0].focus();
    } else if (ke.key === "End" && inputs.length) {
      ke.preventDefault();
      inputs[inputs.length - 1].focus();
    }
  }

  function handleFocus(e: Event) {
    (e.target as HTMLInputElement).select();
  }

  function handlePaste(e: ClipboardEvent) {
    e.preventDefault();
    const data = e.clipboardData || (window as any).clipboardData;
    const raw = data ? data.getData("text") : "";
    const text = sanitize(raw, validationType, sanitizeValue);
    const inputs = boxes(e.target);
    if (inputs.length === 0 || text === "") {
      if (raw) onInvalid?.(raw);
      return;
    }
    const chars = text.slice(0, inputs.length).split("");
    for (let i = 0; i < inputs.length; i++) {
      inputs[i].value = chars[i] || "";
    }
    const focusIdx = Math.min(chars.length, inputs.length - 1);
    inputs[focusIdx].focus();
    sync(e.target);
  }

  const ctx: OTPContextValue = {
    value: val,
    setValue: setVal,
    disabled,
    label,
    validationType,
    sanitizeValue,
    autoSubmit,
    onInvalid,
    onComplete,
    nextIndex: () => indexCounter++,
    rootRef,
    handleInput,
    handleKeyDown,
    handleFocus,
  };

  const mergedRef = composeRefs(ref, (el: Element | null) => {
    rootRef.current = el as HTMLElement | null;
  });

  const fullClass = "krate-otp-field" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    'aria-label': label,
    ...rest,
    ref: mergedRef,
    dir,
    'data-orientation': orientation,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
    role: "group",
    'data-krate-otp-field': "true",
    'data-length': length,
    onPaste: handlePaste,
  };

  if (!('children' in props)) {
    const inputs = Array.from({ length }, (_, i) => (
      <input
        key={i}
        class="krate-otp-field-input"
        type="text"
        inputMode={validationType === 'numeric' ? "numeric" : "text"}
        autoComplete={i === 0 ? "one-time-code" : "off"}
        defaultValue={initial[i] || ""}
        data-prev={initial[i] || ""}
        autoFocus={autoFocus && i === 0 ? true : undefined}
        aria-label={label + " digit " + (i + 1) + " of " + length}
        data-otp-index={String(i)}
        disabled={disabled}
        onInput={handleInput}
        onKeyDown={handleKeyDown}
        onFocus={handleFocus}
      />
    ));
    return (
      <div {...attrs}>
        {inputs}
        {name ? <input type="hidden" name={name} value={initial.join("")} data-otp-value="true" disabled={disabled} /> : null}
      </div>
    );
  }

  return (
    <OTPCtx.Provider value={ctx}>
      {asChild ? <Slot {...attrs}>{props.children}</Slot> : <div {...attrs}>{props.children}</div>}
    </OTPCtx.Provider>
  );
}

export interface OTPFieldInputProps extends NativeInputProps {
  asChild?: boolean;
  index?: number;
}

export function OTPFieldInput(props: OTPFieldInputProps) {
  const ctx = OTPCtx.use();
  const { asChild, index, class: cls, className, disabled, onInput, onKeyDown, onFocus, ...rest } = props;
  const idx = index ?? ctx?.nextIndex() ?? 0;
  const initialChar = ctx?.value()[idx] || "";
  const isDisabled = disabled ?? ctx?.disabled;
  const fullClass = "krate-otp-field-input" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    type: "text",
    inputMode: (ctx?.validationType === 'numeric' ? "numeric" : "text") as 'numeric' | 'text',
    autoComplete: idx === 0 ? "one-time-code" : "off",
    'aria-label': (ctx?.label || "Verification code") + " digit " + (idx + 1),
    ...rest,
    class: fullClass,
    defaultValue: initialChar,
    'data-prev': initialChar,
    'data-otp-index': String(idx),
    'data-disabled': isDisabled ? '' : undefined,
    disabled: isDisabled,
    onInput: (e: Event) => {
      ctx?.handleInput(e);
      (onInput as any)?.(e);
    },
    onKeyDown: (e: KeyboardEvent) => {
      ctx?.handleKeyDown(e);
      (onKeyDown as any)?.(e);
    },
    onFocus: (e: FocusEvent) => {
      ctx?.handleFocus(e);
      (onFocus as any)?.(e);
    },
  };
  if (asChild) return <Slot {...attrs} />;
  return <input {...attrs} />;
}

export function OTPFieldHiddenInput(props: NativeInputProps) {
  const ctx = OTPCtx.use();
  return <input type="hidden" data-otp-value="true" value={ctx?.value() ?? ''} disabled={ctx?.disabled} {...props} />;
}

export interface OTPField {
  Root: typeof OTPField;
  Input: typeof OTPFieldInput;
  HiddenInput: typeof OTPFieldHiddenInput;
}

OTPField.Root = OTPField;
OTPField.Input = OTPFieldInput;
OTPField.HiddenInput = OTPFieldHiddenInput;

export { OTPField as OneTimePasswordField, OTPFieldInput as OneTimePasswordFieldInput, OTPFieldHiddenInput as OneTimePasswordFieldHiddenInput };
export type { OTPFieldProps as OneTimePasswordFieldProps, OTPFieldInputProps as OneTimePasswordFieldInputProps };
