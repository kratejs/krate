import type { NativeDivProps } from '../native';
import { Slot, createScope, createCSSGroup } from '@krate/runtime';
import { OverlayBridge } from '../overlay/overlay-bridge';
import { composeRefs, type Direction } from '../foundation/core';
import { overlayRef, type OverlayOptions } from '../overlay/parts';
import {
  MenuArrow,
  MenuCheckboxItem,
  MenuGroup,
  MenuItemIndicator,
  MenuPortal,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSub,
  MenuSubContent,
  MenuSubTrigger,
} from '../overlay/menu-parts';

const DropdownMenuCtx = createScope<string | null>();

export interface DropdownMenuProps extends NativeDivProps {
  asChild?: boolean;
  label?: string;
  modal?: boolean;
  dir?: Direction;
  /** Value of the content shown initially (a literal, like Tabs `defaultValue`). */
  defaultValue?: string;
  /** Open the first content initially. */
  defaultOpen?: boolean;
  /** Controlled state: true opens the first content, false closes it. Hydrates a small bridge. */
  open?: boolean;
  /** Called with the new state when the overlay opens or closes. Hydrates a small bridge. */
  onOpenChange?: (open: boolean) => void;
  /** Element id: a handle for `openOverlay('#id')` / `closeOverlay('#id')`. */
  id?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Dropdown menu. CSS state via a context-provided CSS scope.
 * Supports Portal, Group, CheckboxItem, RadioGroup, RadioItem, ItemIndicator,
 * Sub / SubTrigger / SubContent, Arrow, and positioning options.
 */
export function DropdownMenu(props: DropdownMenuProps) {
  const open = createCSSGroup<string>(null, { as: 'menu', label: props.label });
  const {
    asChild,
    label: _label,
    modal,
    dir,
    defaultValue: _defaultValue,
    defaultOpen: _defaultOpen,
    open: controlledOpen,
    onOpenChange,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const fullClass = "krate-dropdown-menu" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-modal': modal === false ? 'false' : undefined,
    class: fullClass,
  };
  return (
    <DropdownMenuCtx.Provider value={open}>
      {controlledOpen !== undefined || onOpenChange ? <OverlayBridge open={controlledOpen} onOpenChange={onOpenChange} /> : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </DropdownMenuCtx.Provider>
  );
}

export interface DropdownMenuTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DropdownMenuTrigger(props: DropdownMenuTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = DropdownMenuCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-dropdown-menu-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-dropdown-menu-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
      {children}
    </button>
  );
}

export interface DropdownMenuContentProps extends NativeDivProps, OverlayOptions {
  asChild?: boolean;
  loop?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

function hasMenuOptions(opts: OverlayOptions) {
  return Boolean(
    opts.side ||
      opts.align ||
      opts.sideOffset !== undefined ||
      opts.alignOffset !== undefined ||
      opts.arrowPadding !== undefined ||
      opts.avoidCollisions !== undefined ||
      opts.collisionBoundary ||
      opts.collisionPadding !== undefined ||
      opts.sticky ||
      opts.hideWhenDetached ||
      opts.updatePositionStrategy ||
      opts.onPlaced ||
      opts.onEscapeKeyDown ||
      opts.onPointerDownOutside ||
      opts.onInteractOutside ||
      opts.onOpenAutoFocus ||
      opts.onCloseAutoFocus,
  );
}

export function DropdownMenuContent(props: DropdownMenuContentProps) {
  const {
    asChild,
    loop,
    children,
    class: cls,
    className,
    value,
    side,
    align,
    sideOffset,
    alignOffset,
    arrowPadding,
    avoidCollisions,
    collisionBoundary,
    collisionPadding,
    sticky,
    hideWhenDetached,
    updatePositionStrategy,
    onPlaced,
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    onInteractOutside,
    onOpenAutoFocus,
    onCloseAutoFocus,
    ref,
    ...rest
  } = props;
  const open = DropdownMenuCtx.use();
  const opts: OverlayOptions = {
    side,
    align,
    sideOffset,
    alignOffset,
    arrowPadding,
    avoidCollisions,
    collisionBoundary,
    collisionPadding,
    sticky,
    hideWhenDetached,
    updatePositionStrategy,
    onPlaced,
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    onInteractOutside,
    onOpenAutoFocus,
    onCloseAutoFocus,
  };
  const attachedRef = hasMenuOptions(opts) ? composeRefs(ref, overlayRef(opts, 'dropdown-menu')) : ref;
  const loopAttr = loop === false ? 'false' : undefined;
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={attachedRef}
        data-loop={loopAttr}
        data-force-mount={forceAttr}
        class={"krate-dropdown-menu-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        {...open.panel(value)}
      >
        {children}
      </Slot>
    );
  }
  return (
    <div
      {...rest}
      ref={attachedRef}
      data-loop={loopAttr}
      data-force-mount={forceAttr}
      class={"krate-dropdown-menu-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      {...open.panel(value)}
    >
      {children}
    </div>
  );
}

export interface DropdownMenuItemProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  textValue?: string;
  onSelect?: (event: Event) => void;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DropdownMenuItem(props: DropdownMenuItemProps) {
  const { asChild, textValue, onSelect, onClick, children, class: cls, className, ...rest } = props;
  const open = DropdownMenuCtx.use();
  const fullClass = "krate-dropdown-menu-item" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) {
    const handleClick = onSelect
      ? (e: MouseEvent) => {
          (onClick as any)?.(e);
          if (!e.defaultPrevented) onSelect(e);
        }
      : onClick;
    return (
      <Slot {...rest} data-text-value={textValue} onClick={handleClick} class={fullClass} {...open.close()}>
        {children}
      </Slot>
    );
  }
  if (onSelect) {
    const handleClick = (e: MouseEvent) => {
      (onClick as any)?.(e);
      if (!e.defaultPrevented) onSelect(e);
    };
    return (
      <Slot {...open.close()}>
        <button {...rest} type="button" data-text-value={textValue} onClick={handleClick} class={fullClass}>
          {children}
        </button>
      </Slot>
    );
  }
  return (
    <button {...rest} type="button" data-text-value={textValue} class={fullClass} {...open.close()}>
      {children}
    </button>
  );
}

export function DropdownMenuSeparator() {
  return <div class="krate-dropdown-menu-separator" role="separator" />;
}

export interface DropdownMenuLabelProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DropdownMenuLabel(props: DropdownMenuLabelProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) return <Slot {...rest} class={"krate-dropdown-menu-label" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</Slot>;
  return <div {...rest} class={"krate-dropdown-menu-label" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</div>;
}

export const DropdownMenuPortal = MenuPortal;
export const DropdownMenuGroup = MenuGroup;
export const DropdownMenuCheckboxItem = MenuCheckboxItem;
export const DropdownMenuRadioGroup = MenuRadioGroup;
export const DropdownMenuRadioItem = MenuRadioItem;
export const DropdownMenuItemIndicator = MenuItemIndicator;
export const DropdownMenuSub = MenuSub;
export const DropdownMenuSubTrigger = MenuSubTrigger;
export const DropdownMenuSubContent = MenuSubContent;
export const DropdownMenuArrow = MenuArrow;

export interface DropdownMenu {
  Root: typeof DropdownMenu;
  Trigger: typeof DropdownMenuTrigger;
  Portal: typeof DropdownMenuPortal;
  Content: typeof DropdownMenuContent;
  Group: typeof DropdownMenuGroup;
  Item: typeof DropdownMenuItem;
  CheckboxItem: typeof DropdownMenuCheckboxItem;
  RadioGroup: typeof DropdownMenuRadioGroup;
  RadioItem: typeof DropdownMenuRadioItem;
  ItemIndicator: typeof DropdownMenuItemIndicator;
  Sub: typeof DropdownMenuSub;
  SubTrigger: typeof DropdownMenuSubTrigger;
  SubContent: typeof DropdownMenuSubContent;
  Separator: typeof DropdownMenuSeparator;
  Label: typeof DropdownMenuLabel;
  Arrow: typeof DropdownMenuArrow;
}

DropdownMenu.Root = DropdownMenu;
DropdownMenu.Trigger = DropdownMenuTrigger;
DropdownMenu.Portal = MenuPortal;
DropdownMenu.Content = DropdownMenuContent;
DropdownMenu.Group = MenuGroup;
DropdownMenu.Item = DropdownMenuItem;
DropdownMenu.CheckboxItem = MenuCheckboxItem;
DropdownMenu.RadioGroup = MenuRadioGroup;
DropdownMenu.RadioItem = MenuRadioItem;
DropdownMenu.ItemIndicator = MenuItemIndicator;
DropdownMenu.Sub = MenuSub;
DropdownMenu.SubTrigger = MenuSubTrigger;
DropdownMenu.SubContent = MenuSubContent;
DropdownMenu.Separator = DropdownMenuSeparator;
DropdownMenu.Label = DropdownMenuLabel;
DropdownMenu.Arrow = MenuArrow;
