import { OverlayBridge } from '../overlay/overlay-bridge';
import type { NativeDivProps } from '../native';
import { Slot, createScope, createCSSGroup } from '@krate/runtime';

const CollapsibleCtx = createScope<string | null>();

export interface CollapsibleProps extends NativeDivProps {
  asChild?: boolean;
  /** Disables the collapsible trigger and prevents toggling. */
  disabled?: boolean;
  /** Literal initial open state value (the trigger/content `value`). */
  defaultValue?: string;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  label?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Disclosure (single open/close). CSS state via a context-provided CSS scope.
 */
export function Collapsible(props: CollapsibleProps) {
  const open = createCSSGroup<string>(null, { as: 'disclosure', label: props.label });
  const { asChild, disabled, defaultValue: _defaultValue, defaultOpen: _defaultOpen, open: controlledOpen, onOpenChange, label: _label, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-collapsible" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    'data-scope-disabled': disabled ? '' : undefined,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
  };
  return (
    <CollapsibleCtx.Provider value={open}>
      {controlledOpen !== undefined || onOpenChange ? <OverlayBridge open={controlledOpen} onOpenChange={onOpenChange} /> : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </CollapsibleCtx.Provider>
  );
}

export interface CollapsibleTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function CollapsibleTrigger(props: CollapsibleTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = CollapsibleCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-collapsible-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-collapsible-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
      {children}
    </button>
  );
}

export interface CollapsibleContentProps extends NativeDivProps {
  asChild?: boolean;
  forceMount?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function CollapsibleContent(props: CollapsibleContentProps) {
  const { asChild, forceMount, children, class: cls, className, value, ...rest } = props;
  const open = CollapsibleCtx.use();
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) return <Slot {...rest} data-force-mount={forceAttr} class={"krate-collapsible-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(value)}>{children}</Slot>;
  return (
    <div {...rest} data-force-mount={forceAttr} class={"krate-collapsible-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(value)}>
      {children}
    </div>
  );
}

export interface Collapsible {
  Root: typeof Collapsible;
  Trigger: typeof CollapsibleTrigger;
  Content: typeof CollapsibleContent;
}

Collapsible.Root = Collapsible;
Collapsible.Trigger = CollapsibleTrigger;
Collapsible.Content = CollapsibleContent;
