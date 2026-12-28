import { Slot, createScope, createScopeFlags, createCSSChoice, createCSSFlags } from '@krate/runtime';
import { OverlayBridge } from '../overlay/overlay-bridge';
import type { NativeDivProps } from '../native';
import type { Direction, Orientation } from '../foundation/core';

const ToggleGroupCtx = createScope<string>();
const ToggleGroupMultiCtx = createScopeFlags<string>();

export interface ToggleGroupProps extends NativeDivProps {
  asChild?: boolean;
  /** Single-select or multi-select mode. Defaults to "single". */
  type?: 'single' | 'multiple';
  value?: string | string[];
  defaultValue?: string | string[];
  onValueChange?: (value: any) => void;
  orientation?: Orientation;
  dir?: Direction;
  loop?: boolean;
  rovingFocus?: boolean;
  disabled?: boolean;
  label?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/** Single-select toggle group (radio semantics), zero JS when uncontrolled. */
export function ToggleGroup(props: ToggleGroupProps) {
  if (props.type === 'multiple') {
    return <ToggleGroupMultiple {...props} />;
  }
  const value = createCSSChoice<string>('', { as: 'radiogroup', label: props.label });
  const {
    asChild,
    type: _type,
    value: controlled,
    defaultValue: _dv,
    onValueChange,
    orientation,
    dir,
    loop,
    rovingFocus: _rf,
    disabled,
    label: _label,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const fullClass = "krate-toggle-group" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-orientation': orientation,
    'data-loop': loop === false ? 'false' : undefined,
    'data-scope-disabled': disabled ? '' : undefined,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
  };
  return (
    <ToggleGroupCtx.Provider value={value}>
      {controlled !== undefined || onValueChange ? (
        <OverlayBridge value={typeof controlled === 'string' ? controlled : undefined} onValueChange={onValueChange} />
      ) : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </ToggleGroupCtx.Provider>
  );
}

export interface ToggleGroupItemProps extends NativeDivProps {
  asChild?: boolean;
  disabled?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function ToggleGroupItem(props: ToggleGroupItemProps) {
  const value = ToggleGroupCtx.use();
  const { asChild, value: val, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-toggle-group-item" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass} {...value.trigger(val)}>{children}</Slot>;
  return (
    <button {...rest} class={fullClass} type="button" {...value.trigger(val)}>
      {children}
    </button>
  );
}

/** Multi-select toggle group (checkbox semantics), zero JS. */
export function ToggleGroupMultiple(props: ToggleGroupProps) {
  const {
    asChild,
    type: _type,
    value: _v,
    defaultValue: _dv,
    onValueChange: _ovc,
    orientation,
    dir,
    loop,
    rovingFocus: _rf,
    disabled,
    label: _label,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const flags = createCSSFlags<string>([], { label: props.label });
  const fullClass = "krate-toggle-group" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-orientation': orientation,
    'data-loop': loop === false ? 'false' : undefined,
    'data-scope-disabled': disabled ? '' : undefined,
    'data-disabled': disabled ? '' : undefined,
    class: fullClass,
  };
  return (
    <ToggleGroupMultiCtx.Provider value={flags}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </ToggleGroupMultiCtx.Provider>
  );
}

export function ToggleGroupMultipleItem(props: ToggleGroupItemProps) {
  const flags = ToggleGroupMultiCtx.use();
  const { asChild, value: val, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-toggle-group-item" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass} {...flags.trigger(val as string)}>{children}</Slot>;
  return (
    <button {...rest} class={fullClass} type="button" {...flags.trigger(val as string)}>
      {children}
    </button>
  );
}

export interface ToggleGroup {
  Root: typeof ToggleGroup;
  Item: typeof ToggleGroupItem;
}

ToggleGroup.Root = ToggleGroup;
ToggleGroup.Item = ToggleGroupItem;

export interface ToggleGroupMultiple {
  Root: typeof ToggleGroupMultiple;
  Item: typeof ToggleGroupMultipleItem;
}

ToggleGroupMultiple.Root = ToggleGroupMultiple;
ToggleGroupMultiple.Item = ToggleGroupMultipleItem;
