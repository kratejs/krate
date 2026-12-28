import './accordion.css';
import { OverlayBridge } from '../overlay/overlay-bridge';
import type { NativeDivProps } from '../native';
import { createContext, Slot, createScope, createScopeFlags, createCSSGroup, createCSSFlags } from '@krate/runtime';
import type { Direction, Orientation } from '../foundation/core';

const AccordionCtx = createScope<string | null>();
const AccordionMultiCtx = createScopeFlags<string>();
const AccordionItemValueCtx = createContext<string | undefined>(undefined);

export interface AccordionProps extends NativeDivProps {
  asChild?: boolean;
  /** Single-open or multiple-open mode. Defaults to "single". */
  type?: 'single' | 'multiple';
  /** When type="single", allows closing the open item by clicking it again. Defaults to true. */
  collapsible?: boolean;
  orientation?: Orientation;
  dir?: Direction;
  disabled?: boolean;
  /** Literal initial open item value. */
  defaultValue?: string | string[];
  value?: string | string[];
  onValueChange?: (value: any) => void;
  label?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Accordion. CSS state via a CSS scope provided through context.
 * Supports `type="single" | "multiple"`, `collapsible`, `orientation`,
 * `disabled`, `Accordion.Header`, and Radix-style `value` on `Accordion.Item`.
 */
export function Accordion(props: AccordionProps) {
  if (props.type === 'multiple') {
    return <AccordionMultiple {...(props as AccordionMultipleProps)} />;
  }
  const open = createCSSGroup<string>(null, { as: 'accordion', label: props.label });
  const {
    asChild,
    type: _type,
    collapsible,
    orientation,
    dir,
    disabled,
    defaultValue: _defaultValue,
    value,
    onValueChange,
    label: _label,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const fullClass = "krate-accordion" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-orientation': orientation,
    'data-collapsible': collapsible === false ? 'false' : undefined,
    'data-scope-disabled': disabled ? '' : undefined,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
  };
  return (
    <AccordionCtx.Provider value={open}>
      {value !== undefined || onValueChange ? (
        <OverlayBridge value={typeof value === 'string' ? value : undefined} onValueChange={onValueChange} />
      ) : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </AccordionCtx.Provider>
  );
}

export interface AccordionMultipleProps extends NativeDivProps {
  asChild?: boolean;
  orientation?: Orientation;
  dir?: Direction;
  disabled?: boolean;
  defaultValue?: string[];
  value?: string[];
  onValueChange?: (value: string[]) => void;
  label?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/** Multiple-open accordion: each item toggles independently (checkboxes). */
export function AccordionMultiple(props: AccordionMultipleProps) {
  const { asChild, orientation, dir, disabled, defaultValue: _dv, value: _v, onValueChange: _ovc, label: _label, class: cls, className, children, ...rest } = props;
  const open = createCSSFlags<string>([], { as: 'accordion', label: props.label });
  const fullClass = "krate-accordion" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-orientation': orientation,
    'data-scope-disabled': disabled ? '' : undefined,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
  };
  return (
    <AccordionMultiCtx.Provider value={open}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </AccordionMultiCtx.Provider>
  );
}

export interface AccordionItemProps extends NativeDivProps {
  asChild?: boolean;
  value?: string;
  disabled?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AccordionItem(props: AccordionItemProps) {
  const { asChild, value, disabled, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-accordion-item" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    'data-accordion-item': '',
    'data-value': value,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
  };
  const node = asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>;
  if (value === undefined) return node;
  return <AccordionItemValueCtx.Provider value={value}>{node}</AccordionItemValueCtx.Provider>;
}

export interface AccordionHeaderProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  className?: string;
}

export function AccordionHeader(props: AccordionHeaderProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-accordion-header" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <h3 {...rest} class={fullClass}>{children}</h3>;
}

export interface AccordionTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AccordionTrigger(props: AccordionTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = AccordionCtx.use();
  const resolved = value !== undefined ? value : AccordionItemValueCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-accordion-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-accordion-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved)}>
      <span class="krate-accordion-trigger-text">{children}</span>
      <span class="krate-accordion-trigger-icon" aria-hidden="true"></span>
    </button>
  );
}

export function AccordionMultipleTrigger(props: AccordionTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = AccordionMultiCtx.use();
  const resolved = value !== undefined ? value : AccordionItemValueCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-accordion-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved as string)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-accordion-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved as string)}>
      <span class="krate-accordion-trigger-text">{children}</span>
      <span class="krate-accordion-trigger-icon" aria-hidden="true"></span>
    </button>
  );
}

export interface AccordionContentProps extends NativeDivProps {
  asChild?: boolean;
  forceMount?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AccordionContent(props: AccordionContentProps) {
  const { asChild, forceMount, children, class: cls, className, value, ...rest } = props;
  const open = AccordionCtx.use();
  const resolved = value !== undefined ? value : AccordionItemValueCtx.use();
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) return <Slot {...rest} data-force-mount={forceAttr} class={"krate-accordion-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(resolved)}>{children}</Slot>;
  return (
    <div {...rest} data-force-mount={forceAttr} class={"krate-accordion-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(resolved)}>
      <div class="krate-accordion-content-inner">{children}</div>
    </div>
  );
}

export function AccordionMultipleContent(props: AccordionContentProps) {
  const { asChild, forceMount, children, class: cls, className, value, ...rest } = props;
  const open = AccordionMultiCtx.use();
  const resolved = value !== undefined ? value : AccordionItemValueCtx.use();
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) return <Slot {...rest} data-force-mount={forceAttr} class={"krate-accordion-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(resolved as string)}>{children}</Slot>;
  return (
    <div {...rest} data-force-mount={forceAttr} class={"krate-accordion-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(resolved as string)}>
      <div class="krate-accordion-content-inner">{children}</div>
    </div>
  );
}

export interface Accordion {
  Root: typeof Accordion;
  Item: typeof AccordionItem;
  Header: typeof AccordionHeader;
  Trigger: typeof AccordionTrigger;
  Content: typeof AccordionContent;
}

Accordion.Root = Accordion;
Accordion.Item = AccordionItem;
Accordion.Header = AccordionHeader;
Accordion.Trigger = AccordionTrigger;
Accordion.Content = AccordionContent;

export interface AccordionMultiple {
  Root: typeof AccordionMultiple;
  Item: typeof AccordionItem;
  Header: typeof AccordionHeader;
  Trigger: typeof AccordionMultipleTrigger;
  Content: typeof AccordionMultipleContent;
}

AccordionMultiple.Root = AccordionMultiple;
AccordionMultiple.Item = AccordionItem;
AccordionMultiple.Header = AccordionHeader;
AccordionMultiple.Trigger = AccordionMultipleTrigger;
AccordionMultiple.Content = AccordionMultipleContent;
