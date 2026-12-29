import { Button, type ButtonProps } from '../button/button';
import { Input, type InputProps } from '../input/input';
import { FormErrorSummary } from './error-summary';
import { Textarea, type TextareaProps } from '../textarea/textarea';
import type { NativeDivProps, NativeFormProps } from '../native';
import {
  ComposableFormField,
  FormControl,
  FormFieldCtx,
  FormLabel,
  FormMessage,
  FormValidityState,
  InteractiveForm,
  joinIds,
  readInvalid,
  type FormMessageProps,
  type FormValidityStateProps,
  type ValidityMatcher,
} from './form-parts';

export { FormErrorSummary } from './error-summary';
export type { FormError, FormErrors, FormErrorSummaryProps } from './error-summary';
export { FormLabel, FormControl, FormMessage, FormValidityState };
export type { FormMessageProps, FormValidityStateProps, ValidityMatcher };

/** Every attribute and event of `<form>` is accepted and put on the element. */
export interface FormProps extends NativeFormProps {
  /** A URL or a server action. */
  action?: KrateFormAction;
  method?: 'get' | 'post' | 'dialog';
  /** Called when server errors should be cleared (on submit or reset). */
  onClearServerErrors?: () => void;
  children?: any;
}

/**
 * Form container. Uses native submission and validation with zero JavaScript
 * unless interactive Radix parts (`Form.Control`, `Form.Message`, `onClearServerErrors`)
 * are used.
 */
export function Form(props: FormProps) {
  const { class: cls, className, onClearServerErrors, onSubmit, onReset, children, ...rest } = props;
  if (!onClearServerErrors && !onSubmit && !onReset) {
    return (
      <form {...rest} class={"krate-form" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
        {children}
      </form>
    );
  }
  return <InteractiveForm {...props} />;
}

/** Other attributes and events go on the element around the field. */
export interface FormFieldProps extends NativeDivProps {
  name?: string;
  serverInvalid?: boolean;
  asChild?: boolean;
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
 * A form field. Supports both the zero-JS shorthand (`label`, `description`, `error`)
 * and the composable Radix parts (`Form.Label`, `Form.Control`, `Form.Message`, `Form.ValidityState`).
 */
export function FormField(props: FormFieldProps) {
  if (props.label !== undefined) {
    const { name, serverInvalid = false, label, description, error, required, id, class: cls, className, ...rest } = props;
    const base = "krate-field-" + (id || label.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, ""));
    const descId = description ? base + "-description" : "";
    const errId = error ? base + "-error" : "";
    const describedBy = descId && errId ? descId + " " + errId : descId + errId;
    return (
      <FormFieldCtx.Provider
        value={{
          id: base,
          name: name || base,
          describedBy,
          invalid: !!error || Boolean(serverInvalid),
          serverInvalid: Boolean(serverInvalid),
        }}
      >
        <div {...rest} class={"krate-form-field" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          <label class="krate-form-field-label">
            <span class="krate-form-field-text">
              {label}
              {required ? <span class="krate-form-required" aria-hidden="true"> *</span> : null}
            </span>
            <span class="krate-form-field-control">{props.children}</span>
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
  return <ComposableFormField {...props} />;
}

export interface FormInputProps extends InputProps {}

export function FormInput(props: FormInputProps) {
  const field = FormFieldCtx.use();
  return <Input aria-invalid={readInvalid(field) ? "true" : undefined} {...props} aria-describedby={joinIds(props["aria-describedby"], field.describedBy)} />;
}

export interface FormSubmitProps extends ButtonProps {}

export function FormSubmit(props: FormSubmitProps) {
  return <Button {...props} type="submit" />;
}

export interface FormTextareaProps extends TextareaProps {}

export function FormTextarea(props: FormTextareaProps) {
  const field = FormFieldCtx.use();
  return <Textarea aria-invalid={readInvalid(field) ? "true" : undefined} {...props} aria-describedby={joinIds(props["aria-describedby"], field.describedBy)} />;
}

export interface Form {
  Root: typeof Form;
  Field: typeof FormField;
  Label: typeof FormLabel;
  Control: typeof FormControl;
  Message: typeof FormMessage;
  ValidityState: typeof FormValidityState;
  Input: typeof FormInput;
  Textarea: typeof FormTextarea;
  Submit: typeof FormSubmit;
  ErrorSummary: typeof FormErrorSummary;
}

Form.Root = Form;
Form.Field = FormField;
Form.Label = FormLabel;
Form.Control = FormControl;
Form.Message = FormMessage;
Form.ValidityState = FormValidityState;
Form.Input = FormInput;
Form.Textarea = FormTextarea;
Form.Submit = FormSubmit;
Form.ErrorSummary = FormErrorSummary;
