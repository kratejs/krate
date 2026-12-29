import { createContext, createSignal, Slot } from '@krate/runtime';
import { useId } from 'react';
import { composeRefs, type PartProps } from '../foundation/core';
import type { FormFieldProps, FormProps } from './form';

interface FormRootContextValue {
  serverCleared: () => boolean;
  getFieldValidity: (name: string) => ValidityState | undefined;
  setFieldValidity: (name: string, validity: ValidityState | undefined) => void;
  getFieldValue: (name: string) => string;
  setFieldValue: (name: string, value: string) => void;
  getFormEl: () => HTMLFormElement | null;
}

export const FormRootCtx = createContext<FormRootContextValue | null>(null);

export interface FormFieldContextValue {
  id: string;
  name: string;
  describedBy: string;
  invalid: boolean | (() => boolean);
  serverInvalid: boolean;
  validity?: () => ValidityState | undefined;
  value?: () => string;
  onControlValidity?: (validity: ValidityState | undefined, value: string) => void;
}

export const FormFieldCtx = createContext<FormFieldContextValue>({
  id: '',
  name: '',
  describedBy: '',
  invalid: false,
  serverInvalid: false,
});

export function readInvalid(field: FormFieldContextValue): boolean {
  return typeof field.invalid === 'function' ? field.invalid() : field.invalid;
}

export function joinIds(a?: string, b?: string): string | undefined {
  return a && b ? a + " " + b : a || b || undefined;
}

export function InteractiveForm(props: FormProps) {
  const { class: cls, className, onClearServerErrors, onSubmit, onReset, ref, children, ...rest } = props;
  const [serverCleared, setServerCleared] = createSignal(false);
  const [tick, setTick] = createSignal(0);
  const validities = new Map<string, ValidityState | undefined>();
  const values = new Map<string, string>();
  let formEl: HTMLFormElement | null = null;

  const ctx: FormRootContextValue = {
    serverCleared,
    getFieldValidity: (name) => {
      tick();
      return validities.get(name);
    },
    setFieldValidity: (name, v) => {
      validities.set(name, v);
      setTick((t) => t + 1);
    },
    getFieldValue: (name) => {
      tick();
      return values.get(name) ?? '';
    },
    setFieldValue: (name, val) => {
      values.set(name, val);
      setTick((t) => t + 1);
    },
    getFormEl: () => formEl,
  };

  function handleSubmit(e: Event) {
    setServerCleared(true);
    onClearServerErrors?.();
    (onSubmit as any)?.(e);
  }

  function handleReset(e: Event) {
    setServerCleared(true);
    onClearServerErrors?.();
    validities.clear();
    values.clear();
    setTick((t) => t + 1);
    (onReset as any)?.(e);
  }

  const mergedRef = composeRefs(ref, (el: Element | null) => {
    formEl = el as HTMLFormElement | null;
  });

  return (
    <FormRootCtx.Provider value={ctx}>
      <form
        {...rest}
        ref={mergedRef}
        class={"krate-form" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        onSubmit={handleSubmit}
        onReset={handleReset}
      >
        {children}
      </form>
    </FormRootCtx.Provider>
  );
}

export function ComposableFormField(props: FormFieldProps) {
  const { name, serverInvalid = false, asChild, error, id, class: cls, className, ...rest } = props;
  const root = FormRootCtx.use();
  const generated = useId();
  const fieldId = id || "krate-field-" + (name || generated);
  const fieldName = name || fieldId;
  const [validity, setValidity] = createSignal<ValidityState | undefined>(undefined);
  const [value, setValue] = createSignal('');
  const isInvalid = () => {
    const server = Boolean(serverInvalid) && !root?.serverCleared();
    const v = validity();
    return server || Boolean(error) || (v !== undefined && !v.valid);
  };
  const isValid = () => {
    const v = validity();
    return !isInvalid() && v !== undefined && v.valid;
  };

  function onControlValidity(v: ValidityState | undefined, val: string) {
    setValidity(v);
    setValue(val);
    root?.setFieldValidity(fieldName, v);
    root?.setFieldValue(fieldName, val);
  }

  const fullClass = "krate-form-field" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    'data-invalid': isInvalid() ? '' : undefined,
    'data-valid': isValid() ? '' : undefined,
  };

  return (
    <FormFieldCtx.Provider
      value={{
        id: fieldId,
        name: fieldName,
        describedBy: '',
        invalid: isInvalid,
        serverInvalid: Boolean(serverInvalid),
        validity,
        value,
        onControlValidity,
      }}
    >
      {asChild ? <Slot {...attrs}>{props.children}</Slot> : <div {...attrs}>{props.children}</div>}
    </FormFieldCtx.Provider>
  );
}

export function FormLabel(props: PartProps) {
  const field = FormFieldCtx.use();
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-form-field-label" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    htmlFor: rest.htmlFor ?? (field.id || undefined),
    class: fullClass,
    'data-invalid': readInvalid(field) ? '' : undefined,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <label {...attrs}>{children}</label>;
}

export function FormControl(props: PartProps) {
  const field = FormFieldCtx.use();
  const { asChild, class: cls, className, onInput, onBlur, onInvalid, children, ...rest } = props;
  function sync(e: Event) {
    const el = e.target as HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;
    if (el && 'validity' in el) field.onControlValidity?.(el.validity, el.value);
  }
  const fullClass = "krate-form-control" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    id: rest.id ?? (field.id || undefined),
    name: rest.name ?? (field.name || undefined),
    class: fullClass,
    'aria-invalid': readInvalid(field) ? ('true' as const) : undefined,
    'aria-describedby': joinIds(rest['aria-describedby'], field.describedBy),
    'data-invalid': readInvalid(field) ? '' : undefined,
    onInput: (e: Event) => {
      sync(e);
      (onInput as any)?.(e);
    },
    onBlur: (e: Event) => {
      sync(e);
      (onBlur as any)?.(e);
    },
    onInvalid: (e: Event) => {
      sync(e);
      (onInvalid as any)?.(e);
    },
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <input {...attrs} />;
}

export type ValidityMatcher = keyof ValidityState | ((value: string, formData: FormData) => boolean | Promise<boolean>);

export interface FormMessageProps extends PartProps {
  match?: ValidityMatcher;
  forceMatch?: boolean;
  name?: string;
}

export function FormMessage(props: FormMessageProps) {
  const root = FormRootCtx.use();
  const field = FormFieldCtx.use();
  const { asChild, match, forceMatch, name, class: cls, className, children, ...rest } = props;
  const [asyncMatched, setAsyncMatched] = createSignal(false);

  const shouldShow = () => {
    if (forceMatch) return true;
    const validity = name ? root?.getFieldValidity(name) : field.validity?.();
    const val = name ? root?.getFieldValue(name) ?? '' : field.value?.() ?? '';
    if (!match) return Boolean(field.serverInvalid && !root?.serverCleared()) || Boolean(validity && !validity.valid);
    if (typeof match === 'string') {
      return Boolean(validity && (validity as any)[match]);
    }
    const formEl = root?.getFormEl();
    const formData = formEl && typeof FormData !== 'undefined' ? new FormData(formEl) : new FormData();
    const res = match(val, formData);
    if (res && typeof (res as Promise<boolean>).then === 'function') {
      (res as Promise<boolean>).then((ok) => setAsyncMatched(Boolean(ok)));
      return asyncMatched();
    }
    return Boolean(res);
  };

  if (!shouldShow()) return null;
  const fullClass = "krate-form-field-error" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = { ...rest, class: fullClass, role: 'alert' };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export interface FormValidityStateProps {
  name?: string;
  children: (validity: ValidityState | undefined) => any;
}

export function FormValidityState(props: FormValidityStateProps) {
  const root = FormRootCtx.use();
  const field = FormFieldCtx.use();
  const validity = props.name ? root?.getFieldValidity(props.name) : field.validity?.();
  return <>{props.children(validity)}</>;
}
