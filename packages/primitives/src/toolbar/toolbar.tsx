import { createContext, Slot } from '@krate/runtime';
import type { NativeButtonProps, NativeDivProps } from '../native';
import { createControllableState, type Direction, type Orientation } from '../foundation/core';

export interface ToolbarProps extends NativeDivProps {
  label?: string;
  asChild?: boolean;
  children?: any;
  orientation?: Orientation;
  dir?: Direction;
  loop?: boolean;
}

function controls(root: HTMLElement) {
  return Array.from(root.querySelectorAll<HTMLElement>('button,a[href],[data-toolbar-item]')).filter(
    (el) =>
      el.closest('[role=toolbar]') === root &&
      !el.matches(':disabled,[disabled],[aria-disabled=true],[data-disabled]') &&
      !el.closest('[hidden],[inert]'),
  );
}

function rove(root: HTMLElement, target?: HTMLElement) {
  const items = controls(root);
  const current = target && items.includes(target) ? target : items[0];
  for (const item of items) item.tabIndex = item === current ? 0 : -1;
}

export function Toolbar(props: ToolbarProps) {
  const { asChild, orientation = 'horizontal', dir, label, loop, children, class: cls, className, onKeyDown, onFocus, ref, ...rest } = props;
  function init(el: Element) {
    if (el) queueMicrotask(() => rove(el as HTMLElement));
    if (typeof ref === 'function') ref(el);
    else if (ref && 'current' in ref) ref.current = el;
  }
  function focus(e: FocusEvent) {
    if (onFocus) onFocus(e);
    rove(e.currentTarget as HTMLElement, e.target as HTMLElement);
  }
  function key(e: KeyboardEvent) {
    if (onKeyDown) onKeyDown(e);
    if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
    const root = e.currentTarget as HTMLElement;
    const items = controls(root);
    const index = items.indexOf(e.target as HTMLElement);
    if (index === -1) return;
    const vertical = orientation === 'vertical';
    const rtl = dir === 'rtl' || getComputedStyle(root).direction === 'rtl';
    let next = index;
    if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = items.length - 1;
    else if (e.key === (vertical ? 'ArrowDown' : rtl ? 'ArrowLeft' : 'ArrowRight')) next++;
    else if (e.key === (vertical ? 'ArrowUp' : rtl ? 'ArrowRight' : 'ArrowLeft')) next--;
    else return;
    e.preventDefault();
    if (loop !== false) next = (next + items.length) % items.length;
    if (items[next]) {
      rove(root, items[next]);
      items[next].focus();
    }
  }
  const attrs = {
    'aria-label': label,
    ...rest,
    dir,
    class: "krate-toolbar " + (cls || className || ''),
    role: "toolbar",
    ref: init,
    onKeyDown: key,
    onFocus: focus,
    'aria-orientation': orientation,
    'data-orientation': orientation,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface ToolbarButtonProps extends NativeButtonProps { asChild?: boolean; children?: any }
export function ToolbarButton(props: ToolbarButtonProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const classes = "krate-toolbar-button " + (cls || className || '');
  if (asChild) return <Slot {...rest} class={classes} data-toolbar-item="">{children}</Slot>;
  return <button type="button" {...rest} class={classes} data-toolbar-item="">{children}</button>;
}

export interface ToolbarLinkProps extends NativeDivProps { href?: string; asChild?: boolean; children?: any }
export function ToolbarLink(props: ToolbarLinkProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const classes = "krate-toolbar-link " + (cls || className || '');
  if (asChild) return <Slot {...rest} class={classes} data-toolbar-item="">{children}</Slot>;
  return <a {...rest} class={classes} data-toolbar-item="">{children}</a>;
}

export function ToolbarSeparator(props: NativeDivProps & { asChild?: boolean } = {}) {
  const { asChild, class: cls, className, ...rest } = props;
  const classes = "krate-toolbar-separator " + (cls || className || '');
  if (asChild) return <Slot class={classes} role="separator" aria-orientation="vertical" {...rest} />;
  return <div class={classes} role="separator" aria-orientation="vertical" {...rest} />;
}

export interface ToolbarGroupProps extends NativeDivProps { asChild?: boolean; children?: any }
export function ToolbarGroup(props: ToolbarGroupProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const classes = "krate-toolbar-group " + (cls || className || '');
  if (asChild) return <Slot {...rest} class={classes} role="group">{children}</Slot>;
  return <div {...rest} class={classes} role="group">{children}</div>;
}

interface ToolbarToggleGroupContextValue {
  type: 'single' | 'multiple';
  isPressed: (value: string) => boolean;
  toggle: (value: string) => void;
  disabled?: boolean;
}

const ToolbarToggleGroupCtx = createContext<ToolbarToggleGroupContextValue | null>(null);

export interface ToolbarToggleGroupProps extends NativeDivProps {
  asChild?: boolean;
  type: 'single' | 'multiple';
  value?: string | string[];
  defaultValue?: string | string[];
  onValueChange?: (value: any) => void;
  disabled?: boolean;
  children?: any;
}

export function ToolbarToggleGroup(props: ToolbarToggleGroupProps) {
  const { asChild, type, value, defaultValue, onValueChange, disabled, class: cls, className, ...rest } = props;
  const initial = type === 'multiple' ? (Array.isArray(defaultValue) ? defaultValue : []) : (typeof defaultValue === 'string' ? defaultValue : '');
  const [current, setCurrent] = createControllableState<string | string[]>(
    () => value,
    initial,
    onValueChange,
  );

  function isPressed(val: string) {
    const c = current();
    return Array.isArray(c) ? c.includes(val) : c === val;
  }

  function toggle(val: string) {
    if (disabled) return;
    const c = current();
    if (type === 'multiple') {
      const list = Array.isArray(c) ? c : [];
      setCurrent(list.includes(val) ? list.filter((v) => v !== val) : [...list, val]);
    } else {
      setCurrent(c === val ? '' : val);
    }
  }

  const classes = "krate-toolbar-toggle-group " + (cls || className || '');
  const attrs = { ...rest, class: classes, role: 'group', 'data-disabled': disabled ? '' : undefined };
  return (
    <ToolbarToggleGroupCtx.Provider value={{ type, isPressed, toggle, disabled }}>
      {asChild ? <Slot {...attrs}>{props.children}</Slot> : <div {...attrs}>{props.children}</div>}
    </ToolbarToggleGroupCtx.Provider>
  );
}

export interface ToolbarToggleItemProps extends NativeButtonProps {
  asChild?: boolean;
  value: string;
  children?: any;
}

export function ToolbarToggleItem(props: ToolbarToggleItemProps) {
  const group = ToolbarToggleGroupCtx.use();
  const { asChild, value, disabled, class: cls, className, onClick, children, ...rest } = props;
  const isDisabled = disabled || group?.disabled;
  const pressed = () => Boolean(group?.isPressed(value));

  function handleClick(e: MouseEvent) {
    (onClick as any)?.(e);
    if (!e.defaultPrevented && !isDisabled) group?.toggle(value);
  }

  const classes = "krate-toolbar-toggle-item " + (cls || className || '');
  const attrs = {
    ...rest,
    class: classes,
    'data-toolbar-item': '',
    'aria-pressed': (pressed() ? 'true' : 'false') as 'true' | 'false',
    'data-state': pressed() ? 'on' : 'off',
    'data-disabled': isDisabled ? '' : undefined,
    disabled: isDisabled,
    onClick: handleClick,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <button type="button" {...attrs}>{children}</button>;
}

export interface Toolbar {
  Root: typeof Toolbar;
  Button: typeof ToolbarButton;
  Link: typeof ToolbarLink;
  Separator: typeof ToolbarSeparator;
  Group: typeof ToolbarGroup;
  ToggleGroup: typeof ToolbarToggleGroup;
  ToggleItem: typeof ToolbarToggleItem;
}

Toolbar.Root = Toolbar;
Toolbar.Button = ToolbarButton;
Toolbar.Link = ToolbarLink;
Toolbar.Separator = ToolbarSeparator;
Toolbar.Group = ToolbarGroup;
Toolbar.ToggleGroup = ToolbarToggleGroup;
Toolbar.ToggleItem = ToolbarToggleItem;
