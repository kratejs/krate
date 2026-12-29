import { createContext, createEffect, onCleanup, Slot } from '@krate/runtime';
import { composeRefs, createControllableState, createTypeahead, type PartProps } from '../foundation/core';
import { positionOverlay, type PositionOptions } from './position';
import { OverlayArrow, OverlayPortal } from './parts';

export type MenuCheckedState = boolean | 'indeterminate';

const MenuItemStateCtx = createContext<{ checked: () => MenuCheckedState; disabled?: boolean } | null>(null);
const MenuRadioGroupCtx = createContext<{ value: () => string; setValue: (v: string) => void } | null>(null);

interface MenuSubContextValue {
  open: () => boolean;
  setOpen: (next: boolean) => void;
  triggerRef: { current: HTMLElement | null };
  contentRef: { current: HTMLElement | null };
  scheduleOpen: () => void;
  scheduleClose: () => void;
  cancelTimers: () => void;
}

const MenuSubCtx = createContext<MenuSubContextValue | null>(null);

export function MenuPortal(props: { children?: any; container?: HTMLElement; forceMount?: boolean }) {
  return <OverlayPortal {...props} />;
}

export function MenuGroup(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-menu-group" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} role="group" class={fullClass}>{children}</Slot>;
  return <div {...rest} role="group" class={fullClass}>{children}</div>;
}

export interface MenuCheckboxItemProps extends PartProps {
  checked?: MenuCheckedState;
  defaultChecked?: MenuCheckedState;
  onCheckedChange?: (checked: boolean) => void;
  onSelect?: (event: Event) => void;
  disabled?: boolean;
  textValue?: string;
}

export function MenuCheckboxItem(props: MenuCheckboxItemProps) {
  const {
    asChild,
    checked: controlled,
    defaultChecked = false,
    onCheckedChange,
    onSelect,
    disabled = false,
    textValue,
    class: cls,
    className,
    onClick,
    onKeyDown,
    children,
    ...rest
  } = props;
  const [checked, setChecked] = createControllableState<MenuCheckedState>(
    () => controlled,
    defaultChecked,
    (next) => onCheckedChange?.(next === true),
  );

  function activate(e: Event) {
    if (disabled) return;
    onSelect?.(e);
    if (!e.defaultPrevented) {
      const next = checked() !== true;
      setChecked(next);
    }
  }

  function handleClick(e: MouseEvent) {
    (onClick as any)?.(e);
    if (!e.defaultPrevented) activate(e);
  }

  function handleKeyDown(e: KeyboardEvent) {
    (onKeyDown as any)?.(e);
    if (!e.defaultPrevented && (e.key === 'Enter' || e.key === ' ')) {
      activate(e);
      e.preventDefault();
    }
  }

  const state = () => (checked() === 'indeterminate' ? 'indeterminate' : checked() ? 'checked' : 'unchecked');
  const fullClass =
    "krate-menu-checkbox-item" +
    (disabled ? " krate-menu-item-disabled" : "") +
    (cls ? " " + cls : "") +
    (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    role: 'menuitemcheckbox',
    tabIndex: disabled ? undefined : -1,
    'aria-checked': (checked() === 'indeterminate' ? 'mixed' : checked() ? 'true' : 'false') as 'mixed' | 'true' | 'false',
    'aria-disabled': disabled ? ('true' as const) : undefined,
    'data-state': state(),
    'data-disabled': disabled ? '' : undefined,
    'data-text-value': textValue,
    'data-ka': 'c',
    onClick: handleClick,
    onKeyDown: handleKeyDown,
  };

  return (
    <MenuItemStateCtx.Provider value={{ checked, disabled }}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </MenuItemStateCtx.Provider>
  );
}

export interface MenuRadioGroupProps extends PartProps {
  value?: string;
  defaultValue?: string;
  onValueChange?: (value: string) => void;
}

export function MenuRadioGroup(props: MenuRadioGroupProps) {
  const { asChild, value: controlled, defaultValue = '', onValueChange, class: cls, className, ...rest } = props;
  const [value, setValue] = createControllableState(() => controlled, defaultValue, onValueChange);
  const fullClass = "krate-menu-radio-group" + (cls ? " " + cls : "") + (className ? " " + className : "");
  return (
    <MenuRadioGroupCtx.Provider value={{ value, setValue }}>
      {asChild ? <Slot {...rest} role="group" class={fullClass}>{props.children}</Slot> : <div {...rest} role="group" class={fullClass}>{props.children}</div>}
    </MenuRadioGroupCtx.Provider>
  );
}

export interface MenuRadioItemProps extends PartProps {
  value: string;
  onSelect?: (event: Event) => void;
  disabled?: boolean;
  textValue?: string;
}

export function MenuRadioItem(props: MenuRadioItemProps) {
  const group = MenuRadioGroupCtx.use();
  const { asChild, value, onSelect, disabled = false, textValue, class: cls, className, onClick, onKeyDown, children, ...rest } = props;
  const checked = () => group?.value() === value;

  function activate(e: Event) {
    if (disabled) return;
    onSelect?.(e);
    if (!e.defaultPrevented) group?.setValue(value);
  }

  function handleClick(e: MouseEvent) {
    (onClick as any)?.(e);
    if (!e.defaultPrevented) activate(e);
  }

  function handleKeyDown(e: KeyboardEvent) {
    (onKeyDown as any)?.(e);
    if (!e.defaultPrevented && (e.key === 'Enter' || e.key === ' ')) {
      activate(e);
      e.preventDefault();
    }
  }

  const fullClass =
    "krate-menu-radio-item" +
    (disabled ? " krate-menu-item-disabled" : "") +
    (cls ? " " + cls : "") +
    (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    role: 'menuitemradio',
    tabIndex: disabled ? undefined : -1,
    'aria-checked': (checked() ? 'true' : 'false') as 'true' | 'false',
    'aria-disabled': disabled ? ('true' as const) : undefined,
    'data-state': checked() ? 'checked' : 'unchecked',
    'data-disabled': disabled ? '' : undefined,
    'data-text-value': textValue,
    'data-ka': 'c',
    onClick: handleClick,
    onKeyDown: handleKeyDown,
  };

  return (
    <MenuItemStateCtx.Provider value={{ checked, disabled }}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </MenuItemStateCtx.Provider>
  );
}

export function MenuItemIndicator(props: PartProps & { forceMount?: boolean }) {
  const item = MenuItemStateCtx.use();
  const { asChild, forceMount, class: cls, className, children, ...rest } = props;
  const shown = !item || item.checked() === true || item.checked() === 'indeterminate' || forceMount;
  if (!shown) return null;
  const fullClass = "krate-menu-item-indicator" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const state = item ? (item.checked() === 'indeterminate' ? 'indeterminate' : item.checked() ? 'checked' : 'unchecked') : undefined;
  const attrs = { ...rest, class: fullClass, 'aria-hidden': 'true' as const, 'data-state': state };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export interface MenuSubProps {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  children?: any;
}

export function MenuSub(props: MenuSubProps) {
  const [open, setOpen] = createControllableState(() => props.open, !!props.defaultOpen, props.onOpenChange);
  const triggerRef = { current: null as HTMLElement | null };
  const contentRef = { current: null as HTMLElement | null };
  let openTimer: ReturnType<typeof setTimeout> | undefined;
  let closeTimer: ReturnType<typeof setTimeout> | undefined;

  function cancelTimers() {
    if (openTimer !== undefined) { clearTimeout(openTimer); openTimer = undefined; }
    if (closeTimer !== undefined) { clearTimeout(closeTimer); closeTimer = undefined; }
  }

  function scheduleOpen() {
    cancelTimers();
    openTimer = setTimeout(() => setOpen(true), 100);
  }

  function scheduleClose() {
    cancelTimers();
    closeTimer = setTimeout(() => setOpen(false), 180);
  }

  onCleanup(cancelTimers);

  return (
    <MenuSubCtx.Provider value={{ open, setOpen, triggerRef, contentRef, scheduleOpen, scheduleClose, cancelTimers }}>
      {props.children}
    </MenuSubCtx.Provider>
  );
}

export interface MenuSubTriggerProps extends PartProps {
  disabled?: boolean;
  textValue?: string;
}

export function MenuSubTrigger(props: MenuSubTriggerProps) {
  const sub = MenuSubCtx.use();
  const { asChild, disabled = false, textValue, class: cls, className, ref, onClick, onKeyDown, onPointerEnter, onPointerLeave, children, ...rest } = props;

  function openAndFocus() {
    if (!sub || disabled) return;
    sub.cancelTimers();
    sub.setOpen(true);
    requestAnimationFrame(() => {
      if (!sub.open()) return;
      const first = sub.contentRef.current?.querySelector<HTMLElement>('[role^=menuitem]:not([aria-disabled=true])');
      first?.focus();
    });
  }

  function handleKeyDown(e: KeyboardEvent) {
    (onKeyDown as any)?.(e);
    if (e.defaultPrevented || disabled || !sub) return;
    const rtl = getComputedStyle(e.currentTarget as HTMLElement).direction === 'rtl';
    const openKey = rtl ? 'ArrowLeft' : 'ArrowRight';
    if (e.key === openKey || e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      openAndFocus();
    }
  }

  const mergedRef = composeRefs(ref, (el: Element | null) => {
    if (sub) sub.triggerRef.current = el as HTMLElement | null;
  });
  const fullClass = "krate-menu-sub-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    role: 'menuitem',
    tabIndex: disabled ? undefined : -1,
    'aria-haspopup': 'menu' as const,
    'aria-expanded': (sub?.open() ? 'true' : 'false') as 'true' | 'false',
    'aria-disabled': disabled ? ('true' as const) : undefined,
    'data-state': sub?.open() ? 'open' : 'closed',
    'data-disabled': disabled ? '' : undefined,
    'data-text-value': textValue,
    'data-ka': 'c',
    onClick: (e: MouseEvent) => {
      (onClick as any)?.(e);
      if (!e.defaultPrevented) openAndFocus();
    },
    onKeyDown: handleKeyDown,
    onPointerEnter: (e: PointerEvent) => {
      (onPointerEnter as any)?.(e);
      if (!disabled) sub?.scheduleOpen();
    },
    onPointerLeave: (e: PointerEvent) => {
      (onPointerLeave as any)?.(e);
      if (!disabled) sub?.scheduleClose();
    },
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface MenuSubContentProps extends PartProps, PositionOptions {
  forceMount?: boolean;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
}

export function MenuSubContent(props: MenuSubContentProps) {
  const sub = MenuSubCtx.use();
  const {
    asChild,
    forceMount,
    onEscapeKeyDown,
    side = 'right',
    align = 'start',
    sideOffset = 2,
    alignOffset,
    arrowPadding,
    avoidCollisions,
    collisionBoundary,
    collisionPadding,
    sticky,
    hideWhenDetached,
    updatePositionStrategy,
    onPlaced,
    class: cls,
    className,
    ref,
    onKeyDown,
    onPointerEnter,
    onPointerLeave,
    children,
    ...rest
  } = props;
  let contentEl: HTMLElement | null = null;
  const typeahead = createTypeahead();

  createEffect(() => {
    if (!sub || !sub.open() || !contentEl || !sub.triggerRef.current) return;
    contentEl.dataset.floating = 'menu-sub';
    const stop = positionOverlay(sub.triggerRef.current, contentEl, undefined, {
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
    onCleanup(stop);
  });



  function handleKeyDown(e: KeyboardEvent) {
    (onKeyDown as any)?.(e);
    if (e.defaultPrevented || !sub || !contentEl) return;
    const rtl = getComputedStyle(contentEl).direction === 'rtl';
    const closeKey = rtl ? 'ArrowRight' : 'ArrowLeft';
    if (e.key === 'Escape') {
      e.stopPropagation();
      onEscapeKeyDown?.(e);
      if (!e.defaultPrevented) {
        e.preventDefault();
        sub.setOpen(false);
        sub.triggerRef.current?.focus();
      }
      return;
    }
    if (e.key === closeKey) {
      e.preventDefault();
      e.stopPropagation();
      sub.setOpen(false);
      sub.triggerRef.current?.focus();
      return;
    }
    const items = Array.from(
      contentEl.querySelectorAll<HTMLElement>('[role=menuitem],[role=menuitemcheckbox],[role=menuitemradio]'),
    ).filter((el) => el.closest('[role=menu]') === contentEl && el.getAttribute('aria-disabled') !== 'true');
    const idx = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'ArrowDown' && items.length) {
      e.preventDefault();
      e.stopPropagation();
      items[(idx + 1) % items.length].focus();
    } else if (e.key === 'ArrowUp' && items.length) {
      e.preventDefault();
      e.stopPropagation();
      items[(idx <= 0 ? items.length : idx) - 1].focus();
    } else if (e.key === 'Home' && items[0]) {
      e.preventDefault();
      e.stopPropagation();
      items[0].focus();
    } else if (e.key === 'End' && items.length) {
      e.preventDefault();
      e.stopPropagation();
      items[items.length - 1].focus();
    } else {
      const matched = typeahead(items, items[idx] || null, e);
      if (matched) {
        e.preventDefault();
        e.stopPropagation();
        matched.focus();
      }
    }
  }

  const mergedRef = composeRefs(ref, (el: Element | null) => {
    contentEl = el as HTMLElement | null;
    if (sub) sub.contentRef.current = contentEl;
  });
  const fullClass = "krate-menu-sub-content" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    role: 'menu',
    'data-krate-sub': '',
    hidden: !sub?.open() && !forceMount,
    inert: !sub?.open(),
    'data-state': sub?.open() ? 'open' : 'closed',
    onKeyDown: handleKeyDown,
    onPointerEnter: (e: PointerEvent) => {
      (onPointerEnter as any)?.(e);
      sub?.cancelTimers();
    },
    onPointerLeave: (e: PointerEvent) => {
      (onPointerLeave as any)?.(e);
      sub?.scheduleClose();
    },
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export function MenuArrow(props: PartProps & { width?: number; height?: number }) {
  const { class: cls, className, width, height, style, ...rest } = props;
  const dims: Record<string, string> = {};
  if (width) dims.width = width + 'px';
  if (height) dims.height = height + 'px';
  return (
    <OverlayArrow
      {...rest}
      style={width || height ? { ...dims, ...(typeof style === 'object' ? style : {}) } : style}
      class={"krate-menu-arrow" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}
