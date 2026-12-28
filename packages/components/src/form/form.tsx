import './form.css';
import { createContext } from '@krate/runtime';
import { Button, type ButtonProps } from '../button/button';
import { Input, type InputProps } from '../input/input';
import { FormErrorSummary } from './error-summary';
import { Textarea, type TextareaProps } from '../textarea/textarea';
import type { NativeDivProps, NativeFormProps } from '../native';

export { FormErrorSummary } from './error-summary';
export type { FormError, FormErrors, FormErrorSummaryProps } from './error-summary';

// What a Form.Field tells the control inside it, so the description and error
// are announced with the control and an error marks it invalid.
const FormFieldCtx = createContext<{ describedBy: string; invalid: boolean }>({ describedBy: '', invalid: false });

function joinIds(a?: string, b?: string): string | undefined {
  return a && b ? a + " " + b : a || b || undefined;
}

/** Every attribute and event of `<form>` is accepted and put on the element. */
export interface FormProps extends NativeFormProps {
  /** A URL or a server action. */
  action?: KrateFormAction;
  method?: 'get' | 'post' | 'dialog';
  children?: any;
}

/**
 * Form container. Uses native submission and validation, so it needs no
 * JavaScript. Provide `action`/`method` to submit to a server route.
 */
export function Form(props: FormProps) {
  const { class: cls, className, children, ...rest } = props;
  return (
    <form {...rest} class={"krate-form" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
      {children}
    </form>
  );
}

/** Other attributes and events go on the element around the field. */
export interface FormFieldProps extends NativeDivProps {
  label?: string;
  description?: string;
  error?: string;
  required?: boolean;
  /**
   * Base for the ids of the description and error text. Defaults to a slug of
   * the label, so give fields with the same label different ids.
   */
  id?: string;
  class?: string;
  /** Alias of `class`. */
  className?: string;
  children?: any;
}

/**
 * A labelled field. Its description and error are linked to the control inside
 * with `aria-describedby`, and an error sets `aria-invalid` on it.
 *
 * @deprecated Use `Form.Field` instead.
 */
export function FormField(props: FormFieldProps) {
  const { label, description, error, required, id, class: cls, className, children, ...rest } = props;
  var base = "krate-field-" + (id || (label || "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, ""));
  var descId = description ? base + "-description" : "";
  var errId = error ? base + "-error" : "";
  var describedBy = (descId && errId ? descId + " " + errId : descId + errId);
  return (
    <FormFieldCtx.Provider value={{ describedBy, invalid: !!error }}>
      <div {...rest} class={"krate-form-field" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
        <label class="krate-form-field-label">
          <span class="krate-form-field-text">
            {label}
            {required ? <span class="krate-form-required" aria-hidden="true"> *</span> : null}
          </span>
          <span class="krate-form-field-control">{children}</span>
        </label>
        {description ? <p class="krate-form-field-description" id={descId}>{description}</p> : null}
        {error ? (
          <p class="krate-form-field-error" id={errId} role="alert">
            {error}
          </p>
        ) : null}
      </div>
    </FormFieldCtx.Provider>
  );
}

export interface FormInputProps extends InputProps {}

/** @deprecated Use `Form.Input` instead. */
export function FormInput(props: FormInputProps) {
  const field = FormFieldCtx.use();
  return <Input aria-invalid={field.invalid ? "true" : undefined} {...props} aria-describedby={joinIds(props["aria-describedby"], field.describedBy)} />;
}

export interface FormSubmitProps extends ButtonProps {}

/**
 * Submit button for a {@link Form}.
 *
 * @deprecated Use `Form.Submit` instead.
 */
export function FormSubmit(props: FormSubmitProps) {
  return <Button {...props} type="submit" />;
}

export interface FormTextareaProps extends TextareaProps {}

/** @deprecated Use `Form.Textarea` instead. */
export function FormTextarea(props: FormTextareaProps) {
  const field = FormFieldCtx.use();
  return <Textarea aria-invalid={field.invalid ? "true" : undefined} {...props} aria-describedby={joinIds(props["aria-describedby"], field.describedBy)} />;
}

export interface Form {
  Field: typeof FormField;
  Input: typeof FormInput;
  Textarea: typeof FormTextarea;
  Submit: typeof FormSubmit;
  ErrorSummary: typeof FormErrorSummary;
}

Form.Field = FormField;
Form.Input = FormInput;
Form.Textarea = FormTextarea;
Form.Submit = FormSubmit;
Form.ErrorSummary = FormErrorSummary;
