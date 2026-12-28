import { OverlayBridge } from '../overlay/overlay-bridge';
import type { NativeDivProps } from '../native';
import { Slot, createScope, createCSSChoice } from '@krate/runtime';
import type { Direction, Orientation } from '../foundation/core';

const TabsCtx = createScope<string>();

export interface TabsProps extends NativeDivProps {
  asChild?: boolean;
  /** Orientation of the tab list. Defaults to "horizontal". */
  orientation?: Orientation;
  /** Reading direction for horizontal keyboard navigation. */
  dir?: Direction;
  /** "automatic" activates on focus; "manual" requires Enter/Space. */
  activationMode?: 'automatic' | 'manual';
  /** Literal initial tab value (which panel is shown first). */
  defaultValue?: string;
  value?: string;
  onValueChange?: (value: string) => void;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Tabs. CSS state: the root declares a CSS scope and provides it via context; the
 * parts read it and their `{...scope.trigger/panel(value)}` spreads compile to
 * hidden radios + `:has()` CSS.
 */
export function Tabs(props: TabsProps) {
  const tab = createCSSChoice<string>('', { as: 'tabs' });
  const {
    asChild,
    orientation,
    dir,
    activationMode,
    defaultValue: _defaultValue,
    value,
    onValueChange,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const fullClass = "krate-tabs" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-orientation': orientation,
    'data-activation': activationMode,
    class: fullClass,
  };
  return (
    <TabsCtx.Provider value={tab}>
      {value !== undefined || onValueChange ? <OverlayBridge value={value} onValueChange={onValueChange} /> : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </TabsCtx.Provider>
  );
}

export interface TabsListProps extends NativeDivProps {
  orientation?: Orientation;
  /** Whether keyboard navigation loops from last tab to first. Defaults to true. */
  loop?: boolean;
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function TabsList(props: TabsListProps) {
  const { asChild, children, class: cls, className, orientation, loop, ...rest } = props;
  const fullClass = "krate-tabs-list" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    role: "tablist",
    'aria-orientation': orientation || "horizontal",
    'data-orientation': orientation,
    'data-loop': loop === false ? 'false' : undefined,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface TabsTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function TabsTrigger(props: TabsTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const tab = TabsCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-tabs-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...tab.trigger(value)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-tabs-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...tab.trigger(value)}>
      {children}
    </button>
  );
}

export interface TabsContentProps extends NativeDivProps {
  asChild?: boolean;
  forceMount?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function TabsContent(props: TabsContentProps) {
  const { asChild, forceMount, children, class: cls, className, value, ...rest } = props;
  const tab = TabsCtx.use();
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) return <Slot {...rest} data-force-mount={forceAttr} class={"krate-tabs-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...tab.panel(value)}>{children}</Slot>;
  return (
    <div {...rest} data-force-mount={forceAttr} class={"krate-tabs-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...tab.panel(value)}>
      {children}
    </div>
  );
}

/** Namespaced compound parts (Radix-style). */
export interface Tabs {
  Root: typeof Tabs;
  List: typeof TabsList;
  Trigger: typeof TabsTrigger;
  Content: typeof TabsContent;
}

Tabs.Root = Tabs;
Tabs.List = TabsList;
Tabs.Trigger = TabsTrigger;
Tabs.Content = TabsContent;
