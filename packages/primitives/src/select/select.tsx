import './select.css';
import { positionOverlay, type PositionOptions } from '../overlay/position';
import { createContext, createSignal, createEffect, onMount, onCleanup, Slot } from '@krate/runtime';
import { useId } from 'react';
import type { NativeButtonProps, NativeDivProps } from '../native';
import type { SelectOption } from './native-select';
import { composeRefs, createControllableState, createTypeahead, type Direction, type PartProps } from '../foundation/core';
import { OverlayArrow } from '../overlay/parts';
import { Portal } from '../portal/portal';

export { NativeSelect } from './native-select';
export type { NativeSelectProps, SelectOption } from './native-select';

interface SelectContextValue {
  uid: string;
  value: () => string;
  setValue: (next: string) => void;
  open: () => boolean;
  setOpen: (next: boolean) => void;
  disabled: boolean;
  required: boolean;
  dir?: Direction;
  label?: string;
  triggerRef: { current: HTMLElement | null };
  contentRef: { current: HTMLElement | null };
  viewportRef: { current: HTMLElement | null };
  highlighted: () => string | null;
  setHighlighted: (val: string | null) => void;
  itemLabels: Map<string, string>;
  registerItemLabel: (value: string, label: string) => void;
  labelTick: () => number;
  selectItem: (value: string) => void;
  focusTrigger: () => void;
}

const SelectCtx = createContext<SelectContextValue | null>(null);
const SelectItemCtx = createContext<{ value: string; disabled: boolean; selected: () => boolean } | null>(null);

/** Other attributes and events (and `ref`) go on the button that opens the list. */
export interface SelectProps extends Omit<NativeButtonProps, 'onChange' | 'onInput' | 'value'> {
  options?: SelectOption[];
  placeholder?: string;
  name?: string;
  label?: string;
  defaultValue?: string;
  value?: string;
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  disabled?: boolean;
  required?: boolean;
  dir?: Direction;
  autoComplete?: string;
  /** Base for the ids that link the button to its list (chosen automatically when omitted). */
  id?: string;
  /** Runs with the value of the option the user picks. */
  onValueChange?: (value: string) => void;
  children?: any;
}

/**
 * Select. Supports both the searchable `options` shorthand and the full
 * Radix-style compound tree (`Select.Trigger`, `Select.Value`, `Select.Portal`,
 * `Select.Content`, `Select.Viewport`, `Select.Group`, `Select.Item`, etc.).
 */
export function Select(props: SelectProps) {
  if ('children' in props && !props.options) {
    return <CompoundSelect {...props} />;
  }
  return <OptionsSelect {...props} />;
}

function CompoundSelect(props: SelectProps) {
  const {
    name,
    label,
    defaultValue,
    value: controlledValue,
    open: controlledOpen,
    defaultOpen,
    onOpenChange,
    disabled = false,
    required = false,
    dir,
    autoComplete,
    id,
    form,
    onValueChange,
    class: cls,
    className,
  } = props;
  const generatedId = useId();
  const uid = id || 'krate-select-' + generatedId;
  const [value, setValue] = createControllableState(() => controlledValue, defaultValue ?? '', onValueChange);
  const [open, setOpen] = createControllableState(() => controlledOpen, !!defaultOpen, onOpenChange);
  const [highlighted, setHighlighted] = createSignal<string | null>(null);
  const [labelTick, setLabelTick] = createSignal(0);
  const itemLabels = new Map<string, string>();
  const triggerRef = { current: null as HTMLElement | null };
  const contentRef = { current: null as HTMLElement | null };
  const viewportRef = { current: null as HTMLElement | null };
  let hiddenInput: HTMLInputElement | null = null;

  function registerItemLabel(val: string, text: string) {
    if (itemLabels.get(val) !== text) {
      itemLabels.set(val, text);
      setLabelTick((t) => t + 1);
    }
  }

  function focusTrigger() {
    triggerRef.current?.focus();
  }

  function selectItem(val: string) {
    const before = value();
    setValue(val);
    setOpen(false);
    focusTrigger();
    if (value() !== before && hiddenInput) {
      hiddenInput.value = value();
      hiddenInput.dispatchEvent(new Event('input', { bubbles: true }));
      hiddenInput.dispatchEvent(new Event('change', { bubbles: true }));
    }
  }

  const ctx: SelectContextValue = {
    uid,
    value,
    setValue,
    open,
    setOpen,
    disabled,
    required,
    dir,
    label,
    triggerRef,
    contentRef,
    viewportRef,
    highlighted,
    setHighlighted,
    itemLabels,
    registerItemLabel,
    labelTick,
    selectItem,
    focusTrigger,
  };

  return (
    <SelectCtx.Provider value={ctx}>
      <div class={"krate-select" + (cls ? " " + cls : "") + (className ? " " + className : "")} dir={dir}>
        {name ? (
          <input
            type="hidden"
            name={name}
            form={form}
            disabled={disabled}
            required={required}
            autoComplete={autoComplete}
            value={value()}
            ref={(el: Element) => {
              hiddenInput = el as HTMLInputElement;
            }}
          />
        ) : null}
        {props.children}
      </div>
    </SelectCtx.Provider>
  );
}

export interface SelectTriggerProps extends NativeButtonProps {
  asChild?: boolean;
  children?: any;
}

export function SelectTrigger(props: SelectTriggerProps) {
  const ctx = SelectCtx.use();
  const { asChild, children, class: cls, className, disabled, onClick, onKeyDown, ref, ...rest } = props;
  const isDisabled = disabled || ctx?.disabled;
  const typeahead = createTypeahead();

  function handleClick(e: MouseEvent) {
    (onClick as any)?.(e);
    if (e.defaultPrevented || isDisabled || !ctx) return;
    ctx.setOpen(!ctx.open());
  }

  function handleKeyDown(e: KeyboardEvent) {
    (onKeyDown as any)?.(e);
    if (e.defaultPrevented || isDisabled || !ctx) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp' || e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      ctx.setOpen(true);
      return;
    }
    if (!ctx.open() && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const items = Array.from(ctx.contentRef.current?.querySelectorAll<HTMLElement>('[role=option]:not([data-disabled])') ?? []);
      const match = typeahead(items, items.find(item => item.dataset.value === ctx.value()) ?? null, e);
      if (match?.dataset.value !== undefined) ctx.selectItem(match.dataset.value);
    }
  }

  const mergedRef = composeRefs(ref, (el: Element | null) => {
    if (ctx) ctx.triggerRef.current = el as HTMLElement | null;
  });
  const hasVal = Boolean(ctx?.value());
  const fullClass = "krate-select-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    id: rest.id ?? ctx?.uid,
    role: 'combobox',
    'aria-haspopup': 'listbox' as const,
    'aria-expanded': (ctx?.open() ? 'true' : 'false') as 'true' | 'false',
    'aria-controls': ctx?.open() ? ctx.uid + '-list' : undefined,
    'aria-required': ctx?.required ? ('true' as const) : undefined,
    'aria-label': rest['aria-label'] ?? ctx?.label,
    'data-state': ctx?.open() ? 'open' : 'closed',
    'data-disabled': isDisabled ? '' : undefined,
    'data-placeholder': !hasVal ? '' : undefined,
    disabled: isDisabled,
    onClick: handleClick,
    onKeyDown: handleKeyDown,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <button type="button" {...attrs}>{children}</button>;
}

export interface SelectValueProps extends NativeDivProps {
  asChild?: boolean;
  placeholder?: string;
  children?: any;
}

export function SelectValue(props: SelectValueProps) {
  const ctx = SelectCtx.use();
  const { asChild, placeholder, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-select-value" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const display = () => {
    if (children !== undefined) return children;
    if (!ctx) return placeholder ?? '';
    ctx.labelTick();
    const val = ctx.value();
    if (!val) return placeholder ?? '';
    return ctx.itemLabels.get(val) ?? val;
  };
  if (asChild) return <Slot {...rest} class={fullClass}>{display()}</Slot>;
  return <span {...rest} class={fullClass}>{display()}</span>;
}

export function SelectIcon(props: PartProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-select-icon" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} aria-hidden="true" class={fullClass}>{children}</Slot>;
  return <span {...rest} aria-hidden="true" class={fullClass}>{children ?? '▾'}</span>;
}

export interface SelectPortalProps {
  children?: any;
  container?: Element | DocumentFragment;
  forceMount?: boolean;
}

export function SelectPortal(props: SelectPortalProps) {
  // Keep options registered for the closed trigger and typeahead.
  return <Portal container={props.container}>{props.children}</Portal>;
}

export interface SelectContentProps extends NativeDivProps, PositionOptions {
  asChild?: boolean;
  position?: 'item-aligned' | 'popper';
  forceMount?: boolean;
  onCloseAutoFocus?: (event: Event) => void;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  onPointerDownOutside?: (event: PointerEvent) => void;
  children?: any;
}

export function SelectContent(props: SelectContentProps) {
  const ctx = SelectCtx.use();
  const {
    asChild,
    position = 'popper',
    forceMount: _forceMount,
    onCloseAutoFocus,
    onEscapeKeyDown,
    onPointerDownOutside,
    side = 'bottom',
    align = 'start',
    sideOffset = 4,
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
    children,
    ...rest
  } = props;
  let contentEl: HTMLElement | null = null;
  const typeahead = createTypeahead();

  function getEnabledItems() {
    if (!contentEl) return [];
    return Array.from(contentEl.querySelectorAll<HTMLElement>('[role=option]')).filter(
      (el) => !el.hasAttribute('data-disabled') && el.getAttribute('aria-disabled') !== 'true',
    );
  }

  function closeWithFocus(refocus: boolean) {
    if (!ctx) return;
    ctx.setOpen(false);
    if (refocus) {
      const ev = new Event('closeAutoFocus', { cancelable: true });
      onCloseAutoFocus?.(ev);
      if (!ev.defaultPrevented) ctx.focusTrigger();
    }
  }

  createEffect(() => {
    if (!ctx || !ctx.open() || !contentEl) return;
    const cleanups: Array<() => void> = [];
    const el = contentEl;
    const trigger = ctx.triggerRef.current;
    if (trigger) {
      el.dataset.floating = 'select';
      cleanups.push(
        positionOverlay(trigger, el, undefined, {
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
        }),
      );
    }
    const items = getEnabledItems();
    const selectedEl = items.find((i) => i.dataset.value === ctx.value()) || items[0];
    ctx.setHighlighted(selectedEl?.dataset.value ?? null);
    const frame = requestAnimationFrame(() => {
      if (ctx.open() && el.isConnected) (selectedEl ?? el).focus();
    });
    cleanups.push(() => cancelAnimationFrame(frame));
    const doc = el.ownerDocument;
    function onPointerDown(e: PointerEvent) {
      const target = e.target as Node;
      if (el.contains(target) || trigger?.contains(target)) return;
      onPointerDownOutside?.(e);
      if (!e.defaultPrevented) closeWithFocus(false);
    }
    doc.addEventListener('pointerdown', onPointerDown);
    cleanups.push(() => doc.removeEventListener('pointerdown', onPointerDown));
    onCleanup(() => cleanups.forEach((fn) => fn()));
  });



  function onKeyDown(e: KeyboardEvent) {
    if (!ctx) return;
    const items = getEnabledItems();
    const current = items.find((i) => i.dataset.value === ctx.highlighted()) || (e.target as HTMLElement);
    const idx = items.indexOf(current);
    if (e.key === 'Escape') {
      onEscapeKeyDown?.(e);
      if (!e.defaultPrevented) {
        e.preventDefault();
        closeWithFocus(true);
      }
      return;
    }
    if (e.key === 'Tab') {
      closeWithFocus(false);
      return;
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      const next = items[(idx + 1) % items.length];
      if (next) {
        ctx.setHighlighted(next.dataset.value || null);
        next.focus();
      }
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      const prev = items[(idx - 1 + items.length) % items.length];
      if (prev) {
        ctx.setHighlighted(prev.dataset.value || null);
        prev.focus();
      }
      return;
    }
    if (e.key === 'Home') {
      e.preventDefault();
      const first = items[0];
      if (first) {
        ctx.setHighlighted(first.dataset.value || null);
        first.focus();
      }
      return;
    }
    if (e.key === 'End') {
      e.preventDefault();
      const last = items[items.length - 1];
      if (last) {
        ctx.setHighlighted(last.dataset.value || null);
        last.focus();
      }
      return;
    }
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      const target = items.find((i) => i.dataset.value === ctx.highlighted());
      if (target?.dataset.value !== undefined) ctx.selectItem(target.dataset.value);
      return;
    }
    const matched = typeahead(items, current, e);
    if (matched) {
      e.preventDefault();
      ctx.setHighlighted(matched.dataset.value || null);
      matched.focus();
    }
  }

  const mergedRef = composeRefs(ref, (node: Element | null) => {
    contentEl = node as HTMLElement | null;
    if (ctx) ctx.contentRef.current = contentEl;
  });
  const fullClass = "krate-select-content" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    tabIndex: -1,
    'data-state': ctx?.open() ? 'open' : 'closed',
    hidden: !ctx?.open(),
    inert: !ctx?.open(),
    'data-position': position,
    dir: ctx?.dir,
    onKeyDown,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export function SelectViewport(props: PartProps) {
  const ctx = SelectCtx.use();
  const { asChild, class: cls, className, ref, children, ...rest } = props;
  const mergedRef = composeRefs(ref, (node: Element | null) => {
    if (ctx) ctx.viewportRef.current = node as HTMLElement | null;
  });
  const fullClass = "krate-select-viewport" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    role: 'listbox',
    'aria-labelledby': rest['aria-labelledby'] ?? (rest['aria-label'] || ctx?.label ? undefined : ctx?.triggerRef.current?.id || ctx?.uid),
    id: ctx ? ctx.uid + '-list' : undefined,
    'aria-label': rest['aria-label'] ?? ctx?.label,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export function SelectGroup(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-select-group" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} role="group" class={fullClass}>{children}</Slot>;
  return <div {...rest} role="group" class={fullClass}>{children}</div>;
}

export function SelectLabel(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-select-label" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <div {...rest} class={fullClass}>{children}</div>;
}

export interface SelectItemProps extends PartProps {
  value: string;
  disabled?: boolean;
  textValue?: string;
}

export function SelectItem(props: SelectItemProps) {
  const ctx = SelectCtx.use();
  const { asChild, value, disabled = false, textValue, class: cls, className, ref, children, ...rest } = props;
  let itemEl: HTMLElement | null = null;
  const selected = () => ctx?.value() === value;
  const highlighted = () => ctx?.highlighted() === value;

  onMount(() => {
    if (ctx) {
      const label = itemEl?.querySelector('.krate-select-item-text')?.textContent?.trim() ?? textValue ?? itemEl?.textContent?.trim() ?? value;
      ctx.registerItemLabel(value, label);
    }
  });

  function onClick(e: MouseEvent) {
    if (disabled || !ctx) return;
    e.preventDefault();
    ctx.selectItem(value);
  }

  function onPointerMove() {
    if (!disabled && ctx && ctx.highlighted() !== value) {
      ctx.setHighlighted(value);
      itemEl?.focus();
    }
  }

  const mergedRef = composeRefs(ref, (node: Element | null) => {
    itemEl = node as HTMLElement | null;
  });
  const fullClass =
    'krate-select-item' +
    (selected() ? ' krate-select-item-selected' : '') +
    (disabled ? ' krate-select-item-disabled' : '') +
    (highlighted() ? ' krate-select-item-active' : '') +
    (cls ? ' ' + cls : '') +
    (className ? ' ' + className : '');

  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    role: 'option',
    tabIndex: disabled ? undefined : -1,
    'data-value': value,
    'data-text-value': textValue,
    'data-state': selected() ? 'checked' : 'unchecked',
    'data-highlighted': highlighted() ? '' : undefined,
    'data-disabled': disabled ? '' : undefined,
    'aria-selected': (selected() ? 'true' : 'false') as 'true' | 'false',
    'aria-disabled': disabled ? ('true' as const) : undefined,
    onMouseDown: (e: Event) => e.preventDefault(),
    onPointerMove,
    onClick,
  };

  return (
    <SelectItemCtx.Provider value={{ value, disabled, selected }}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </SelectItemCtx.Provider>
  );
}

export function SelectItemText(props: PartProps) {
  const ctx = SelectCtx.use();
  const item = SelectItemCtx.use();
  const { asChild, class: cls, className, ref, children, ...rest } = props;
  let el: HTMLElement | null = null;
  onMount(() => {
    if (ctx && item && el?.textContent) {
      ctx.registerItemLabel(item.value, el.textContent.trim());
    }
  });
  const mergedRef = composeRefs(ref, (node: Element | null) => {
    el = node as HTMLElement | null;
  });
  const fullClass = "krate-select-item-text" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} ref={mergedRef} class={fullClass}>{children}</Slot>;
  return <span {...rest} ref={mergedRef} class={fullClass}>{children}</span>;
}

export function SelectItemIndicator(props: PartProps & { forceMount?: boolean }) {
  const item = SelectItemCtx.use();
  const { asChild, forceMount, class: cls, className, children, ...rest } = props;
  if (item && !item.selected() && !forceMount) return null;
  const fullClass = "krate-select-item-indicator" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} aria-hidden="true" class={fullClass}>{children}</Slot>;
  return <span {...rest} aria-hidden="true" class={fullClass}>{children}</span>;
}

export function SelectSeparator(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-select-separator" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} aria-hidden="true" class={fullClass}>{children}</Slot>;
  return <div {...rest} aria-hidden="true" class={fullClass}>{children}</div>;
}

function makeScrollButton(dir: -1 | 1, clsName: string) {
  return function SelectScrollButton(props: PartProps) {
    const ctx = SelectCtx.use();
    const { asChild, class: cls, className, children, ...rest } = props;
    let timer: ReturnType<typeof setInterval> | undefined;
    function start() {
      stop();
      timer = setInterval(() => {
        if (ctx?.viewportRef.current) ctx.viewportRef.current.scrollTop += dir * 8;
      }, 30);
    }
    function stop() {
      if (timer !== undefined) {
        clearInterval(timer);
        timer = undefined;
      }
    }
    onCleanup(stop);
    const fullClass = clsName + (cls ? " " + cls : "") + (className ? " " + className : "");
    const attrs = { ...rest, 'aria-hidden': 'true' as const, class: fullClass, onPointerEnter: start, onPointerLeave: stop, onClick: () => { if (ctx?.viewportRef.current) ctx.viewportRef.current.scrollTop += dir * 32; } };
    if (asChild) return <Slot {...attrs}>{children}</Slot>;
    return <div {...attrs}>{children ?? (dir < 0 ? '▲' : '▼')}</div>;
  };
}

export const SelectScrollUpButton = makeScrollButton(-1, 'krate-select-scroll-up');
export const SelectScrollDownButton = makeScrollButton(1, 'krate-select-scroll-down');

export function SelectArrow(props: PartProps & { width?: number; height?: number }) {
  const { class: cls, className, width, height, style, ...rest } = props;
  const dims: Record<string, string> = {};
  if (width) dims.width = width + 'px';
  if (height) dims.height = height + 'px';
  return (
    <OverlayArrow
      {...rest}
      style={width || height ? { ...dims, ...(typeof style === 'object' ? style : {}) } : style}
      class={"krate-select-arrow" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}

/** Existing searchable Select implementation for the `options` shorthand. */
function OptionsSelect(props: SelectProps) {
  const { options: optionList, placeholder, name, label, defaultValue, value: controlled, open: controlledOpen, defaultOpen, onOpenChange, disabled, id, onValueChange, form, onKeyDown, class: cls, className, ...rest } = props;
  const generatedId = useId();
  const uid = id || 'krate-select-' + generatedId;
  const options = optionList || [];
  function value(): string {
    if (controlled !== undefined) return controlled;
    const own = picked();
    return own === null ? defaultValue || '' : own;
  }

  function labelOf(v: string): string {
    for (let i = 0; i < options.length; i++) {
      if (options[i].value === v) return options[i].label || options[i].value;
    }
    return '';
  }
  const [localOpen, setLocalOpen] = createSignal(!!defaultOpen);
  function open() { return controlledOpen === undefined ? localOpen() : controlledOpen; }
  function setOpen(next: boolean) {
    if (next === open()) return;
    if (controlledOpen === undefined) setLocalOpen(next);
    if (onOpenChange) onOpenChange(next);
  }
  const [query, setQuery] = createSignal('');
  const [picked, setPicked] = createSignal<string | null>(null);
  const [active, setActive] = createSignal(-1);
  let root: HTMLElement | null = null;

  function matches(o: SelectOption, q: string): boolean {
    if (!q) return true;
    q = q.toLowerCase();
    return (o.label || o.value).toLowerCase().includes(q) || o.value.toLowerCase().includes(q);
  }

  function filtered(): SelectOption[] {
    const q = query();
    return options.filter((o) => matches(o, q));
  }

  function step(from: number, dir: number): number {
    const list = filtered();
    if (list.length === 0) return -1;
    let i = from;
    for (let n = 0; n < list.length; n++) {
      i = (i + dir + list.length) % list.length;
      if (!list[i].disabled) return i;
    }
    return -1;
  }

  function reveal() {
    requestAnimationFrame(() => {
      if (!root) return;
      const el = root.querySelector('[data-active="true"]') as HTMLElement | null;
      if (el && el.scrollIntoView) el.scrollIntoView({ block: 'nearest' });
    });
  }

  function focusFilter() {
    requestAnimationFrame(() => {
      if (!root) return;
      const input = root.querySelector('.krate-select-filter') as HTMLElement | null;
      if (input) input.focus();
    });
  }

  function focusTrigger() {
    if (!root) return;
    const btn = root.querySelector('.krate-select-trigger') as HTMLElement | null;
    if (btn) btn.focus();
  }

  function openList() {
    if (disabled) return;
    setQuery('');
    const list = options;
    let selected = -1;
    for (let i = 0; i < list.length; i++) {
      if (list[i].value === value() && !list[i].disabled) selected = i;
    }
    setActive(selected >= 0 ? selected : step(-1, 1));
    setOpen(true);
    focusFilter();
    reveal();
  }

  function closeList(refocus: boolean) {
    setOpen(false);
    setQuery('');
    if (refocus) focusTrigger();
  }

  function choose(o: SelectOption) {
    if (o.disabled) return;
    const before = value();
    if (controlled === undefined) setPicked(o.value);
    closeList(true);
    if (o.value === before) return;
    if (onValueChange) onValueChange(o.value);
    if (controlled !== undefined) return;
    const field = root && (root.querySelector('input[type="hidden"]') as HTMLInputElement | null);
    if (field) {
      field.value = o.value;
      field.dispatchEvent(new Event('input', { bubbles: true }));
      field.dispatchEvent(new Event('change', { bubbles: true }));
    }
  }

  createEffect(() => {
    if (!open()) return;
    let stop: (() => void) | undefined;
    const frame = requestAnimationFrame(() => {
      const trigger = root?.querySelector<HTMLElement>('.krate-select-trigger');
      const popup = root?.querySelector<HTMLElement>('.krate-select-content');
      if (popup && trigger) stop = positionOverlay(trigger, popup);
    });
    return () => { cancelAnimationFrame(frame); stop?.(); };
  });

  onMount(() => {
    function onDoc(e: Event) {
      if (root && !root.contains(e.target as Node)) {
        setOpen(false);
      }
    }
    document.addEventListener('pointerdown', onDoc);
    onCleanup(() => {
      document.removeEventListener('pointerdown', onDoc);
    });
  });

  function onTriggerKeyDown(e: any) {
    if (onKeyDown) onKeyDown(e);
    if (e.defaultPrevented) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open()) openList();
    }
  }

  function onFilterKeyDown(e: KeyboardEvent) {
    const list = filtered();
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActive(step(active(), 1));
      reveal();
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActive(step(active(), -1));
      reveal();
    } else if (e.key === 'Home') {
      e.preventDefault();
      setActive(step(-1, 1));
      reveal();
    } else if (e.key === 'End') {
      e.preventDefault();
      setActive(step(0, -1));
      reveal();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (e.isComposing) return;
      const o = list[active()];
      if (o) choose(o);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      closeList(true);
    } else if (e.key === 'Tab') {
      closeList(false);
    }
  }

  function onFocusOut(e: FocusEvent) {
    const next = e.relatedTarget as Node | null;
    if (next && root && !root.contains(next)) setOpen(false);
  }

  return (
    <div class={"krate-select" + (cls ? " " + cls : "") + (className ? " " + className : "")} ref={(el: Element) => { root = el as HTMLElement; }} onBlur={onFocusOut}>
      <input type="hidden" name={name} form={form} disabled={disabled} value={value()} />
      <button
        aria-label={label}
        {...rest}
        id={id}
        class="krate-select-trigger"
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        data-state={open() ? 'open' : 'closed'}
        aria-expanded={open() ? 'true' : 'false'}
        aria-controls={open() ? uid + '-list' : undefined}
        disabled={disabled}
        onClick={() => { if (open()) { closeList(false); } else { openList(); } }}
        onKeyDown={onTriggerKeyDown}
      >
        <span class="krate-select-value">{labelOf(value()) || placeholder || 'Select...'}</span>
        <span class="krate-select-icon" aria-hidden="true"></span>
      </button>
      {open() ? (
        <div class="krate-select-content">
          <div class="krate-select-filter-wrapper">
            <input
              class="krate-select-filter"
              type="text"
              role="combobox"
              aria-expanded="true"
              aria-controls={uid + '-list'}
              aria-activedescendant={active() >= 0 ? uid + '-opt-' + active() : undefined}
              aria-autocomplete="list"
              placeholder="Search..."
              aria-label="Search options"
              value={query()}
              onInput={(e: any) => {
                setQuery(e.target.value);
                setActive(step(-1, 1));
              }}
              onKeyDown={onFilterKeyDown}
            />
          </div>
          <div class="krate-select-viewport" role="listbox" id={uid + '-list'} aria-label={label}>
            {options.filter((o) => matches(o, query())).map((o, i) => (
              <div
                key={o.value}
                id={uid + '-opt-' + i}
                class={'krate-select-item' + (o.value === value() ? ' krate-select-item-selected' : '') + (o.disabled ? ' krate-select-item-disabled' : '') + (i === active() ? ' krate-select-item-active' : '')}
                role="option"
                data-highlighted={i === active() ? '' : undefined}
                data-disabled={o.disabled ? '' : undefined}
                data-state={o.value === value() ? 'checked' : 'unchecked'}
                data-active={i === active() ? 'true' : undefined}
                aria-selected={o.value === value() ? 'true' : 'false'}
                aria-disabled={o.disabled ? 'true' : undefined}
                onMouseDown={(e: Event) => { e.preventDefault(); }}
                onMouseMove={() => { if (!o.disabled && active() !== i) setActive(i); }}
                onClick={() => { choose(o); }}
              >
                <span class="krate-select-item-text">{o.label || o.value}</span>
                {o.value === value() ? <span class="krate-select-item-indicator" aria-hidden="true"></span> : null}
              </div>
            ))}
            {options.filter((o) => matches(o, query())).length === 0 ? <div class="krate-select-empty">No results.</div> : null}
          </div>
        </div>
      ) : null}
    </div>
  );
}

export interface Select {
  Root: typeof Select;
  Trigger: typeof SelectTrigger;
  Value: typeof SelectValue;
  Icon: typeof SelectIcon;
  Portal: typeof SelectPortal;
  Content: typeof SelectContent;
  Viewport: typeof SelectViewport;
  Group: typeof SelectGroup;
  Label: typeof SelectLabel;
  Item: typeof SelectItem;
  ItemText: typeof SelectItemText;
  ItemIndicator: typeof SelectItemIndicator;
  Separator: typeof SelectSeparator;
  ScrollUpButton: typeof SelectScrollUpButton;
  ScrollDownButton: typeof SelectScrollDownButton;
  Arrow: typeof SelectArrow;
}

Select.Root = Select;
Select.Trigger = SelectTrigger;
Select.Value = SelectValue;
Select.Icon = SelectIcon;
Select.Portal = SelectPortal;
Select.Content = SelectContent;
Select.Viewport = SelectViewport;
Select.Group = SelectGroup;
Select.Label = SelectLabel;
Select.Item = SelectItem;
Select.ItemText = SelectItemText;
Select.ItemIndicator = SelectItemIndicator;
Select.Separator = SelectSeparator;
Select.ScrollUpButton = SelectScrollUpButton;
Select.ScrollDownButton = SelectScrollDownButton;
Select.Arrow = SelectArrow;
