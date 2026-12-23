// Types of the native attributes the form components pass on to their element.
// Types only: importing this file adds nothing to a page.

type Data = { [name: `data-${string}`]: unknown };

/** Attributes the JSX types leave out, in the spellings the compiler takes. */
interface Extra extends Data {
  enterKeyHint?: 'enter' | 'done' | 'go' | 'next' | 'previous' | 'search' | 'send';
  enterkeyhint?: 'enter' | 'done' | 'go' | 'next' | 'previous' | 'search' | 'send';
  inputmode?: 'none' | 'text' | 'tel' | 'url' | 'email' | 'numeric' | 'decimal' | 'search';
  popoverTarget?: string;
  popoverTargetAction?: 'toggle' | 'show' | 'hide';
  dirName?: string;
  dirname?: string;
  autofocus?: boolean;
  spellCheck?: boolean | 'true' | 'false';
  onInvalid?: (e: Event) => void;
  onSelect?: (e: Event) => void;
}

/** Children are typed by each component. */
type Own = 'children' | 'type' | 'autofocus' | 'dirName' | 'onInvalid' | 'onSelect';

export interface NativeInputProps extends Omit<JSX.InputHTMLAttributes, Own>, Extra {}
export interface NativeTextareaProps extends Omit<JSX.TextareaHTMLAttributes, Own>, Extra {
  defaultValue?: string | number;
}
export interface NativeSelectElementProps extends Omit<JSX.SelectHTMLAttributes, Own>, Extra {
  defaultValue?: string | number | readonly string[];
}
export interface NativeButtonProps extends Omit<JSX.ButtonHTMLAttributes, Own>, Extra {
  formaction?: string;
  formmethod?: string;
  formnovalidate?: boolean;
  formtarget?: string;
  formenctype?: string;
}
export interface NativeLabelProps extends Omit<JSX.LabelHTMLAttributes, Own>, Extra {}
export interface NativeFormProps extends Omit<JSX.FormHTMLAttributes, Own | 'method'>, Extra {
  novalidate?: boolean;
  enctype?: string;
  autocomplete?: string;
}
export interface NativeDivProps extends Omit<JSX.HTMLAttributes, Own>, Extra {}
/** The parts of a table: `children` and every attribute of their element. */
type Part<A> = Omit<A, Own> & Extra & { children?: any };
export type NativeTableProps = Part<JSX.TableHTMLAttributes>;
export type NativeTablePartProps = Part<JSX.HTMLAttributes>;
export type NativeThProps = Part<JSX.ThHTMLAttributes>;
export type NativeTdProps = Part<JSX.TdHTMLAttributes> & { colspan?: number; rowspan?: number };
