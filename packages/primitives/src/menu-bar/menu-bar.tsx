import { OverlayBridge } from '../overlay/overlay-bridge';
import type { NativeDivProps } from '../native';
import { createContext, Slot, createScope, createCSSGroup } from '@krate/runtime';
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

const MenuBarCtx = createScope<string | null>();
const MenuBarMenuValueCtx = createContext<string | undefined>(undefined);

export interface MenuBarProps extends NativeDivProps {
  asChild?: boolean;
  label?: string;
  dir?: Direction;
  loop?: boolean;
  defaultValue?: string;
  value?: string;
  onValueChange?: (value: string) => void;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/** Menu bar. CSS state: one radio group whose selected option is the open menu. */
export function MenuBar(props: MenuBarProps) {
  const open = createCSSGroup<string>(null, { as: 'menubar', label: props.label });
  const { asChild, label: _label, dir, loop, defaultValue: _defaultValue, value, onValueChange, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-menu-bar" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'data-loop': loop === false ? 'false' : undefined,
    class: fullClass,
  };
  return (
    <MenuBarCtx.Provider value={open}>
      {value !== undefined || onValueChange ? <OverlayBridge value={value} onValueChange={onValueChange} /> : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </MenuBarCtx.Provider>
  );
}

export interface MenuBarMenuProps {
  value?: string;
  children?: any;
}

export function MenuBarMenu(props: MenuBarMenuProps) {
  if (props.value === undefined) return <>{props.children}</>;
  return <MenuBarMenuValueCtx.Provider value={props.value}>{props.children}</MenuBarMenuValueCtx.Provider>;
}

export interface MenuBarTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function MenuBarTrigger(props: MenuBarTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = MenuBarCtx.use();
  const resolved = value !== undefined ? value : MenuBarMenuValueCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-menu-bar-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-menu-bar-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved)}>
      {children}
    </button>
  );
}

export interface MenuBarContentProps extends NativeDivProps, OverlayOptions {
  asChild?: boolean;
  loop?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

function hasMenuBarOptions(opts: OverlayOptions) {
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

export function MenuBarContent(props: MenuBarContentProps) {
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
  const open = MenuBarCtx.use();
  const resolved = value !== undefined ? value : MenuBarMenuValueCtx.use();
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
  const attachedRef = hasMenuBarOptions(opts) ? composeRefs(ref, overlayRef(opts, 'menubar')) : ref;
  const loopAttr = loop === false ? 'false' : undefined;
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={attachedRef}
        data-loop={loopAttr}
        data-force-mount={forceAttr}
        class={"krate-menu-bar-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        {...open.panel(resolved)}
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
      class={"krate-menu-bar-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      {...open.panel(resolved)}
    >
      {children}
    </div>
  );
}

export interface MenuBarItemProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  textValue?: string;
  onSelect?: (event: Event) => void;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function MenuBarItem(props: MenuBarItemProps) {
  const { asChild, textValue, onSelect, onClick, children, class: cls, className, ...rest } = props;
  const open = MenuBarCtx.use();
  const fullClass = "krate-menu-bar-item" + (cls ? " " + cls : "") + (className ? " " + className : "");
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

export function MenuBarSeparator() {
  return <div class="krate-menu-bar-separator" role="separator" />;
}

export interface MenuBarLabelProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function MenuBarLabel(props: MenuBarLabelProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) return <Slot {...rest} class={"krate-menu-bar-label" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</Slot>;
  return <div {...rest} class={"krate-menu-bar-label" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</div>;
}

export const MenuBarPortal = MenuPortal;
export const MenuBarGroup = MenuGroup;
export const MenuBarCheckboxItem = MenuCheckboxItem;
export const MenuBarRadioGroup = MenuRadioGroup;
export const MenuBarRadioItem = MenuRadioItem;
export const MenuBarItemIndicator = MenuItemIndicator;
export const MenuBarSub = MenuSub;
export const MenuBarSubTrigger = MenuSubTrigger;
export const MenuBarSubContent = MenuSubContent;
export const MenuBarArrow = MenuArrow;

export interface MenuBar {
  Root: typeof MenuBar;
  Menu: typeof MenuBarMenu;
  Trigger: typeof MenuBarTrigger;
  Portal: typeof MenuBarPortal;
  Content: typeof MenuBarContent;
  Group: typeof MenuBarGroup;
  Item: typeof MenuBarItem;
  CheckboxItem: typeof MenuBarCheckboxItem;
  RadioGroup: typeof MenuBarRadioGroup;
  RadioItem: typeof MenuBarRadioItem;
  ItemIndicator: typeof MenuBarItemIndicator;
  Sub: typeof MenuBarSub;
  SubTrigger: typeof MenuBarSubTrigger;
  SubContent: typeof MenuBarSubContent;
  Separator: typeof MenuBarSeparator;
  Label: typeof MenuBarLabel;
  Arrow: typeof MenuBarArrow;
}

MenuBar.Root = MenuBar;
MenuBar.Menu = MenuBarMenu;
MenuBar.Trigger = MenuBarTrigger;
MenuBar.Portal = MenuPortal;
MenuBar.Content = MenuBarContent;
MenuBar.Group = MenuGroup;
MenuBar.Item = MenuBarItem;
MenuBar.CheckboxItem = MenuCheckboxItem;
MenuBar.RadioGroup = MenuRadioGroup;
MenuBar.RadioItem = MenuRadioItem;
MenuBar.ItemIndicator = MenuItemIndicator;
MenuBar.Sub = MenuSub;
MenuBar.SubTrigger = MenuSubTrigger;
MenuBar.SubContent = MenuSubContent;
MenuBar.Separator = MenuBarSeparator;
MenuBar.Label = MenuBarLabel;
MenuBar.Arrow = MenuArrow;

export { MenuBar as Menubar, MenuBarMenu as MenubarMenu };
export type { MenuBarProps as MenubarProps, MenuBarMenuProps as MenubarMenuProps };
