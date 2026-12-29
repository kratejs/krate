import { positionOverlay, type PositionOptions } from '../overlay/position';
import './context-menu.css';
import { createContext, createEffect, onCleanup, Slot } from '@krate/runtime';
import { createControllableState, createTypeahead, type Direction } from '../foundation/core';
import { Portal } from '../portal/portal';
import {
  MenuArrow,
  MenuCheckboxItem,
  MenuGroup,
  MenuItemIndicator,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSub,
  MenuSubContent,
  MenuSubTrigger,
} from '../overlay/menu-parts';

interface ContextMenuContextValue {
  open: () => boolean;
  setOpen: (next: boolean) => void;
  positionOptions: PositionOptions;
  setPositionOptions: (opts: PositionOptions) => void;
}

const ContextMenuCtx = createContext<ContextMenuContextValue | null>(null);

export interface ContextMenuProps {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  dir?: Direction;
  modal?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Context menu. Right-click, long-press on touch, or press ContextMenu / Shift+F10
 * on the focused trigger to open it. Supports controlled state, typeahead, submenus,
 * checkbox/radio items, groups, indicators, and collision positioning.
 */
export function ContextMenu(props: ContextMenuProps) {
  const [open, setOpen] = createControllableState(() => props.open, !!props.defaultOpen, props.onOpenChange);
  let stop: (() => void) | undefined;
  let lastTrigger: HTMLElement | null = null;
  let longPressTimer: ReturnType<typeof setTimeout> | undefined;
  let touchStart: { x: number; y: number } | null = null;
  let posOpts: PositionOptions = {};
  const typeahead = createTypeahead();

  function handleClickOutside() {
    setOpen(false);
  }

  createEffect(() => {
    const handler = handleClickOutside;
    let timer: ReturnType<typeof setTimeout> | undefined;
    if (open()) {
      timer = setTimeout(() => {
        document.addEventListener("click", handler);
      }, 0);
    }
    return () => {
      stop?.();
      stop = undefined;
      if (timer) clearTimeout(timer);
      document.removeEventListener("click", handler);
    };
  });

  onCleanup(() => {
    if (longPressTimer !== undefined) clearTimeout(longPressTimer);
  });

  function enabledItems(root: Element): HTMLElement[] {
    return Array.prototype.slice.call(
      root.querySelectorAll(
        "[data-krate-context-menu-item]:not([aria-disabled='true']),[role=menuitemcheckbox]:not([aria-disabled='true']),[role=menuitemradio]:not([aria-disabled='true']),.krate-menu-sub-trigger:not([aria-disabled='true'])",
      ),
    ).filter((el: HTMLElement) => !el.closest('[data-krate-sub]')) as HTMLElement[];
  }

  function openAt(root: Element, trigger: HTMLElement, clientX: number, clientY: number) {
    lastTrigger = trigger;
    setOpen(true);
    requestAnimationFrame(() => {
      const popup = root.querySelector<HTMLElement>('[data-krate-context-menu-content]') ||
        document.querySelector<HTMLElement>('[data-krate-context-menu-content]');
      if (!popup || !open()) return;
      stop?.();
      popup.dataset.floating = 'context-menu';
      stop = positionOverlay(trigger, popup, { x: clientX, y: clientY }, posOpts);
      const items = enabledItems(popup);
      if (items[0]) items[0].focus();
    });
  }

  function closeMenu(refocus: boolean) {
    setOpen(false);
    if (refocus && lastTrigger) lastTrigger.focus();
  }

  function handleContextMenu(e: MouseEvent) {
    const trigger = (e.target as HTMLElement).closest("[data-krate-context-menu-trigger]") as HTMLElement | null;
    if (trigger) {
      e.preventDefault();
      let x = e.clientX;
      let y = e.clientY;
      if (x === 0 && y === 0) {
        const r = trigger.getBoundingClientRect();
        x = r.left + 8;
        y = r.bottom - 8;
      }
      openAt(e.currentTarget as Element, trigger, x, y);
    }
  }

  function clearLongPress() {
    if (longPressTimer !== undefined) {
      clearTimeout(longPressTimer);
      longPressTimer = undefined;
    }
    touchStart = null;
  }

  function handlePointerDown(e: PointerEvent) {
    if (e.pointerType !== 'touch') return;
    const trigger = (e.target as HTMLElement).closest("[data-krate-context-menu-trigger]") as HTMLElement | null;
    if (!trigger) return;
    const root = e.currentTarget as Element;
    const x = e.clientX;
    const y = e.clientY;
    touchStart = { x, y };
    clearLongPress();
    touchStart = { x, y };
    longPressTimer = setTimeout(() => {
      openAt(root, trigger, x, y);
      clearLongPress();
    }, 500);
  }

  function handlePointerMove(e: PointerEvent) {
    if (!touchStart) return;
    if (Math.hypot(e.clientX - touchStart.x, e.clientY - touchStart.y) > 10) {
      clearLongPress();
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    const root = e.currentTarget as HTMLElement;
    const target = e.target as HTMLElement;
    if (target.closest('[data-krate-sub]')) return;
    if (!open()) {
      const trigger = target.closest("[data-krate-context-menu-trigger]") as HTMLElement | null;
      if (trigger && (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey))) {
        e.preventDefault();
        const r = trigger.getBoundingClientRect();
        openAt(root, trigger, r.left + 8, r.bottom - 8);
      }
      return;
    }
    const items = enabledItems(root);
    const index = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (items.length) items[(index + 1) % items.length].focus();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (items.length) items[(index <= 0 ? items.length : index) - 1].focus();
    } else if (e.key === "Home") {
      e.preventDefault();
      if (items[0]) items[0].focus();
    } else if (e.key === "End") {
      e.preventDefault();
      if (items.length) items[items.length - 1].focus();
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (index !== -1) items[index].click();
    } else if (e.key === "Escape") {
      e.preventDefault();
      closeMenu(true);
    } else if (e.key === "Tab") {
      closeMenu(false);
    } else {
      const matched = typeahead(items, items[index] || null, e);
      if (matched) {
        e.preventDefault();
        matched.focus();
      }
    }
  }

  function handleClick(e: MouseEvent) {
    const item = (e.target as HTMLElement).closest("[data-krate-context-menu-item]");
    if (item && item.getAttribute("aria-disabled") !== "true") closeMenu(true);
  }

  return (
    <ContextMenuCtx.Provider
      value={{
        open,
        setOpen,
        positionOptions: posOpts,
        setPositionOptions: (opts) => {
          posOpts = opts;
        },
      }}
    >
      <div
        class={"krate-context-menu" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")}
        dir={props.dir}
        data-state={open() ? "open" : "closed"}
        onContextMenu={handleContextMenu}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={clearLongPress}
        onPointerCancel={clearLongPress}
        onKeyDown={handleKeyDown}
        onClick={handleClick}
      >
        {props.children}
      </div>
    </ContextMenuCtx.Provider>
  );
}

export interface ContextMenuTriggerProps {
  asChild?: boolean;
  disabled?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function ContextMenuTrigger(props: ContextMenuTriggerProps) {
  const attrs = {
    class: "krate-context-menu-trigger" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : ""),
    'data-krate-context-menu-trigger': props.disabled ? undefined : "true",
    'data-disabled': props.disabled ? '' : undefined,
    tabIndex: props.disabled ? undefined : 0,
    'aria-haspopup': "menu" as const,
  };
  if (props.asChild) return <Slot {...attrs}>{props.children}</Slot>;
  return <div {...attrs}>{props.children}</div>;
}

export function ContextMenuPortal(props: { children?: any; container?: Element | DocumentFragment; forceMount?: boolean }) {
  const ctx = ContextMenuCtx.use();
  if (ctx && !ctx.open() && !props.forceMount) return null;
  return <Portal container={props.container}>{props.children}</Portal>;
}

export interface ContextMenuContentProps extends PositionOptions {
  asChild?: boolean;
  forceMount?: boolean;
  children?: any;
  /** Accessible name of the menu (default "Context menu"). */
  label?: string;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function ContextMenuContent(props: ContextMenuContentProps) {
  const ctx = ContextMenuCtx.use();
  const {
    asChild,
    forceMount: _fm,
    children,
    label,
    class: cls,
    className,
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
  } = props;
  if (ctx) {
    ctx.setPositionOptions({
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
    });
  }
  const attrs = {
    class: "krate-context-menu-content" + (cls ? " " + cls : "") + (className ? " " + className : ""),
    'data-krate-context-menu-content': "true",
    'data-state': ctx?.open() ? 'open' : 'closed',
    role: "menu",
    'aria-label': label || "Context menu",
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface ContextMenuItemProps {
  asChild?: boolean;
  children?: any;
  disabled?: boolean;
  textValue?: string;
  onSelect?: () => void;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function ContextMenuItem(props: ContextMenuItemProps) {
  const attrs = {
    class:
      "krate-context-menu-item" +
      (props.disabled ? " krate-context-menu-item-disabled" : "") +
      (props.class ? " " + props.class : "") +
      (props.className ? " " + props.className : ""),
    role: "menuitem",
    tabIndex: -1,
    'aria-disabled': props.disabled ? ("true" as const) : undefined,
    'data-disabled': props.disabled ? '' : undefined,
    'data-text-value': props.textValue,
    'data-krate-context-menu-item': "true",
    onClick: props.disabled ? undefined : props.onSelect,
  };
  if (props.asChild) return <Slot {...attrs}>{props.children}</Slot>;
  return <div {...attrs}>{props.children}</div>;
}

export interface ContextMenuSeparatorProps {
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function ContextMenuSeparator(props: ContextMenuSeparatorProps) {
  return <div class={"krate-context-menu-separator" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} role="separator" />;
}

export interface ContextMenuLabelProps {
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function ContextMenuLabel(props: ContextMenuLabelProps) {
  return <div class={"krate-context-menu-label" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} role="presentation">{props.children}</div>;
}

export const ContextMenuGroup = MenuGroup;
export const ContextMenuCheckboxItem = MenuCheckboxItem;
export const ContextMenuRadioGroup = MenuRadioGroup;
export const ContextMenuRadioItem = MenuRadioItem;
export const ContextMenuItemIndicator = MenuItemIndicator;
export const ContextMenuSub = MenuSub;
export const ContextMenuSubTrigger = MenuSubTrigger;
export const ContextMenuSubContent = MenuSubContent;
export const ContextMenuArrow = MenuArrow;

export interface ContextMenu {
  Root: typeof ContextMenu;
  Trigger: typeof ContextMenuTrigger;
  Portal: typeof ContextMenuPortal;
  Content: typeof ContextMenuContent;
  Group: typeof ContextMenuGroup;
  Item: typeof ContextMenuItem;
  CheckboxItem: typeof ContextMenuCheckboxItem;
  RadioGroup: typeof ContextMenuRadioGroup;
  RadioItem: typeof ContextMenuRadioItem;
  ItemIndicator: typeof ContextMenuItemIndicator;
  Sub: typeof ContextMenuSub;
  SubTrigger: typeof ContextMenuSubTrigger;
  SubContent: typeof ContextMenuSubContent;
  Separator: typeof ContextMenuSeparator;
  Label: typeof ContextMenuLabel;
  Arrow: typeof ContextMenuArrow;
}

ContextMenu.Root = ContextMenu;
ContextMenu.Trigger = ContextMenuTrigger;
ContextMenu.Portal = ContextMenuPortal;
ContextMenu.Content = ContextMenuContent;
ContextMenu.Group = MenuGroup;
ContextMenu.Item = ContextMenuItem;
ContextMenu.CheckboxItem = MenuCheckboxItem;
ContextMenu.RadioGroup = MenuRadioGroup;
ContextMenu.RadioItem = MenuRadioItem;
ContextMenu.ItemIndicator = MenuItemIndicator;
ContextMenu.Sub = MenuSub;
ContextMenu.SubTrigger = MenuSubTrigger;
ContextMenu.SubContent = MenuSubContent;
ContextMenu.Separator = ContextMenuSeparator;
ContextMenu.Label = ContextMenuLabel;
ContextMenu.Arrow = MenuArrow;
