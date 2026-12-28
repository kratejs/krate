import './navigation-menu.css';
import { OverlayBridge } from '../overlay/overlay-bridge';
import type { NativeDivProps } from '../native';
import { createContext, Slot, createScope, createCSSGroup } from '@krate/runtime';
import type { Direction, Orientation, PartProps } from '../foundation/core';
import { NavigationMenuViewport } from './navigation-menu-viewport';

export { NavigationMenuViewport };

const NavigationMenuCtx = createScope<string | null>();
const NavigationItemValueCtx = createContext<string | undefined>(undefined);

export interface NavigationMenuProps extends NativeDivProps {
  asChild?: boolean;
  label?: string;
  dir?: Direction;
  orientation?: Orientation;
  /** Delay in ms before opening a menu on hover. */
  delayDuration?: number;
  /** Grace period in ms when moving between triggers before re-applying delay. */
  skipDelayDuration?: number;
  defaultValue?: string;
  value?: string;
  onValueChange?: (value: string) => void;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Navigation menu. CSS state: one radio group whose selected option is open.
 * Supports Radix parts: List, Item, Trigger, Content, Link, Indicator, Viewport, Sub.
 */
export function NavigationMenu(props: NavigationMenuProps) {
  const open = createCSSGroup<string>(null, { as: 'nav', label: props.label });
  const {
    asChild,
    label,
    dir,
    orientation = 'horizontal',
    delayDuration,
    skipDelayDuration,
    defaultValue: _defaultValue,
    value,
    onValueChange,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const fullClass = "krate-navigation-menu" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    dir,
    'aria-label': label,
    'data-orientation': orientation,
    'data-delay': delayDuration,
    'data-skip-delay': skipDelayDuration,
    class: fullClass,
  };
  return (
    <NavigationMenuCtx.Provider value={open}>
      {value !== undefined || onValueChange ? <OverlayBridge value={value} onValueChange={onValueChange} /> : null}
      {asChild ? <Slot {...attrs}>{children}</Slot> : <nav {...attrs}>{children}</nav>}
    </NavigationMenuCtx.Provider>
  );
}

export function NavigationMenuList(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-navigation-menu-list" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <ul {...rest} class={fullClass}>{children}</ul>;
}

export interface NavigationMenuItemProps extends PartProps {
  value?: string;
}

export function NavigationMenuItem(props: NavigationMenuItemProps) {
  const { asChild, value, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-navigation-menu-item" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const node = asChild ? <Slot {...rest} class={fullClass}>{children}</Slot> : <li {...rest} class={fullClass}>{children}</li>;
  if (value === undefined) return node;
  return <NavigationItemValueCtx.Provider value={value}>{node}</NavigationItemValueCtx.Provider>;
}

export function NavigationMenuSub(props: NavigationMenuProps) {
  return <NavigationMenu {...props} />;
}

export interface NavigationMenuTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function NavigationMenuTrigger(props: NavigationMenuTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = NavigationMenuCtx.use();
  const resolved = value !== undefined ? value : NavigationItemValueCtx.use();
  if (asChild) return <Slot {...rest} class={"krate-navigation-menu-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved)}>{children}</Slot>;
  return (
    <button {...rest} type="button" class={"krate-navigation-menu-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(resolved)}>
      {children}
    </button>
  );
}

export interface NavigationMenuContentProps extends NativeDivProps {
  asChild?: boolean;
  forceMount?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function NavigationMenuContent(props: NavigationMenuContentProps) {
  const { asChild, forceMount, children, class: cls, className, value, ...rest } = props;
  const open = NavigationMenuCtx.use();
  const resolved = value !== undefined ? value : NavigationItemValueCtx.use();
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) return <Slot {...rest} data-force-mount={forceAttr} class={"krate-navigation-menu-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(resolved)}>{children}</Slot>;
  return (
    <div {...rest} data-force-mount={forceAttr} class={"krate-navigation-menu-content" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.panel(resolved)}>
      {children}
    </div>
  );
}

export interface NavigationMenuLinkProps extends NativeDivProps {
  asChild?: boolean;
  active?: boolean;
  onSelect?: (event: Event) => void;
  href?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function NavigationMenuLink(props: NavigationMenuLinkProps) {
  const { asChild, active, onSelect, href, children, class: cls, className, ...rest } = props;
  const classes = "krate-navigation-menu-link" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (onSelect) {
    const { onClick, ...other } = rest;
    const handleClick = (e: MouseEvent) => {
      (onClick as any)?.(e);
      if (!e.defaultPrevented) onSelect(e);
    };
    if (asChild) return <Slot {...other} class={classes} href={href} data-active={active ? '' : undefined} aria-current={active ? 'page' : undefined} onClick={handleClick}>{children}</Slot>;
    return <Link prefetch={false} {...(other as any)} class={classes} href={href as string} data-active={active ? '' : undefined} aria-current={active ? 'page' : undefined} onClick={handleClick}>{children}</Link>;
  }
  if (active) {
    if (asChild) return <Slot {...rest} class={classes} href={href} data-active="" aria-current="page">{children}</Slot>;
    return <Link prefetch={false} {...(rest as any)} class={classes} href={href as string} data-active="" aria-current="page">{children}</Link>;
  }
  if (asChild) return <Slot {...rest} class={classes} href={href}>{children}</Slot>;
  return <Link prefetch={false} {...(rest as any)} class={classes} href={href as string}>{children}</Link>;
}

export function NavigationMenuIndicator(props: PartProps & { forceMount?: boolean }) {
  const { asChild, forceMount, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-navigation-menu-indicator" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = { ...rest, 'aria-hidden': 'true' as const, 'data-force-mount': forceMount ? 'true' : undefined, class: fullClass };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface NavigationMenu {
  Root: typeof NavigationMenu;
  List: typeof NavigationMenuList;
  Item: typeof NavigationMenuItem;
  Trigger: typeof NavigationMenuTrigger;
  Content: typeof NavigationMenuContent;
  Link: typeof NavigationMenuLink;
  Indicator: typeof NavigationMenuIndicator;
  Viewport: typeof NavigationMenuViewport;
  Sub: typeof NavigationMenuSub;
}

NavigationMenu.Root = NavigationMenu;
NavigationMenu.List = NavigationMenuList;
NavigationMenu.Item = NavigationMenuItem;
NavigationMenu.Trigger = NavigationMenuTrigger;
NavigationMenu.Content = NavigationMenuContent;
NavigationMenu.Link = NavigationMenuLink;
NavigationMenu.Indicator = NavigationMenuIndicator;
NavigationMenu.Viewport = NavigationMenuViewport;
NavigationMenu.Sub = NavigationMenuSub;
