import './slider.css';
import { createContext, Slot } from '@krate/runtime';
import type { NativeInputProps } from '../native';
import { composeRefs, createControllableState, type Direction, type Orientation, type PartProps } from '../foundation/core';

interface SliderContextValue {
  values: () => number[];
  min: number;
  max: number;
  step: number;
  minStepsBetweenThumbs: number;
  orientation: Orientation;
  dir?: Direction;
  inverted: boolean;
  disabled: boolean;
  label?: string;
  updateThumb: (index: number, next: number, commit?: boolean) => void;
  commit: () => void;
  trackRef: { current: HTMLElement | null };
  nextThumbIndex: () => number;
}

const SliderCtx = createContext<SliderContextValue | null>(null);

/** Every attribute and event of `<input>` is accepted for the native shorthand. */
export interface SliderProps extends Omit<NativeInputProps, 'value' | 'defaultValue' | 'min' | 'max' | 'step'> {
  min?: number | string;
  max?: number | string;
  step?: number | string;
  value?: number | string | number[];
  defaultValue?: number | string | number[];
  onValueChange?: (value: number[]) => void;
  onValueCommit?: (value: number[]) => void;
  orientation?: Orientation;
  dir?: Direction;
  inverted?: boolean;
  minStepsBetweenThumbs?: number;
  asChild?: boolean;
  children?: any;
  /** Accessible name. */
  label?: string;
  /**
   * Runs on every value change while the handle moves, as in React. Opt-in: a
   * Slider that passes no handler stays script-free.
   */
  onChange?: NativeInputProps['onChange'];
}

function clamp(n: number, min: number, max: number) {
  return Math.min(max, Math.max(min, n));
}

function snap(value: number, min: number, max: number, step: number) {
  const stepped = Math.round((value - min) / step) * step + min;
  const decimals = (String(step).split('.')[1] || '').length;
  return clamp(Number(stepped.toFixed(decimals)), min, max);
}

/**
 * Slider. Uses the native `<input type="range">` with zero JavaScript for the
 * single-thumb shorthand. Pass compound children (`Slider.Track`, `Slider.Range`,
 * `Slider.Thumb`) or an array value for multi-thumb ranges, vertical orientation,
 * inverted mode, and `onValueCommit`.
 */
export function Slider(props: SliderProps) {
  const isCompound =
    'children' in props ||
    Array.isArray(props.value) ||
    Array.isArray(props.defaultValue) ||
    props.orientation === 'vertical' ||
    Boolean(props.inverted) ||
    Boolean(props.onValueChange) ||
    Boolean(props.onValueCommit);

  if (!isCompound) {
    const {
      label,
      min,
      max,
      step,
      value,
      defaultValue,
      class: cls,
      className,
      onValueChange: _ovc,
      onValueCommit: _ovk,
      orientation: _o,
      dir: _d,
      inverted: _i,
      minStepsBetweenThumbs: _m,
      asChild: _a,
      children: _c,
      ...rest
    } = props;
    return (
      <input
        aria-label={label}
        {...rest}
        type="range"
        class={"krate-slider" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        min={min === undefined ? 0 : min}
        max={max === undefined ? 100 : max}
        step={step === undefined ? 1 : step}
        value={value !== undefined ? (value as number | string) : defaultValue === undefined ? 0 : (defaultValue as number | string)}
      />
    );
  }

  return <CompoundSlider {...props} />;
}

function toArray(val: number | string | number[] | undefined, fallback: number): number[] {
  if (Array.isArray(val)) return val.map(Number);
  if (val !== undefined) return [Number(val)];
  return [fallback];
}

function CompoundSlider(props: SliderProps) {
  const {
    min: rawMin = 0,
    max: rawMax = 100,
    step: rawStep = 1,
    value,
    defaultValue,
    onValueChange,
    onValueCommit,
    orientation = 'horizontal',
    dir,
    inverted = false,
    minStepsBetweenThumbs = 0,
    disabled = false,
    name,
    form,
    label,
    asChild,
    class: cls,
    className,
    ...rest
  } = props;

  const min = Number(rawMin);
  const max = Number(rawMax);
  const step = Number(rawStep) || 1;
  const controlledArr = value !== undefined ? toArray(value, min) : undefined;
  const initialArr = toArray(defaultValue, min);
  const [values, setValues] = createControllableState(() => controlledArr, initialArr, onValueChange);
  const trackRef = { current: null as HTMLElement | null };
  let thumbCounter = 0;

  function updateThumb(index: number, nextRaw: number, shouldCommit = false) {
    if (disabled) return;
    const current = [...values()];
    if (index < 0 || index >= current.length) return;
    const gap = minStepsBetweenThumbs * step;
    const low = index > 0 ? current[index - 1] + gap : min;
    const high = index < current.length - 1 ? current[index + 1] - gap : max;
    const clamped = clamp(snap(nextRaw, min, max, step), low, high);
    if (clamped !== current[index]) {
      current[index] = clamped;
      setValues(current);
    }
    if (shouldCommit) onValueCommit?.(current);
  }

  function commit() {
    onValueCommit?.(values());
  }

  const ctx: SliderContextValue = {
    values,
    min,
    max,
    step,
    minStepsBetweenThumbs,
    orientation,
    dir,
    inverted,
    disabled: Boolean(disabled),
    label,
    updateThumb,
    commit,
    trackRef,
    nextThumbIndex: () => thumbCounter++,
  };

  const fullClass = "krate-slider krate-slider-root" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...(rest as any),
    class: fullClass,
    dir,
    'data-orientation': orientation,
    'data-disabled': disabled ? '' : undefined,
  };

  return (
    <SliderCtx.Provider value={ctx}>
      {asChild ? (
        <Slot {...attrs}>{props.children}</Slot>
      ) : (
        <span {...attrs}>
          {props.children || (
            <SliderTrack>
              <SliderRange />
            </SliderTrack>
          )}
          {props.children ? null : values().map((_, i) => <SliderThumb key={i} />)}
          {name
            ? values().map((v, i) => (
                <input key={i} type="hidden" name={name} form={form} disabled={disabled} value={String(v)} />
              ))
            : null}
        </span>
      )}
    </SliderCtx.Provider>
  );
}

function startDrag(ctx: SliderContextValue | null, e: PointerEvent, index?: number) {
  if (!ctx || ctx.disabled || e.defaultPrevented || e.button !== 0 || !e.isPrimary || !ctx.trackRef.current) return;
  const target = e.currentTarget as HTMLElement;
  const track = ctx.trackRef.current;
  function valueFromEvent(e: PointerEvent) {
    const el = track;
    if (!ctx) return 0;
    const rect = el.getBoundingClientRect();
    let ratio: number;
    if (ctx.orientation === 'vertical') {
      ratio = rect.height ? (rect.bottom - e.clientY) / rect.height : 0;
    } else {
      const rtl = ctx.dir === 'rtl' || getComputedStyle(el).direction === 'rtl';
      const raw = rect.width ? (e.clientX - rect.left) / rect.width : 0;
      ratio = rtl ? 1 - raw : raw;
    }
    if (ctx.inverted) ratio = 1 - ratio;
    return ctx.min + clamp(ratio, 0, 1) * (ctx.max - ctx.min);
  }

  const val = valueFromEvent(e);
  const current = ctx.values();
  let nearest = 0;
  let bestDist = Infinity;
  for (let i = 0; i < current.length; i++) {
    const dist = Math.abs(current[i] - val);
    if (dist < bestDist) {
      bestDist = dist;
      nearest = i;
    }
  }
  const active = index ?? nearest;
  e.preventDefault();
  target.setPointerCapture(e.pointerId);
  track.closest('.krate-slider-root')?.querySelectorAll<HTMLElement>('[role=slider]')[active]?.focus();
  if (index === undefined) ctx.updateThumb(active, val);
  const move = (event: PointerEvent) => {
    if (event.pointerId === e.pointerId) ctx.updateThumb(active, valueFromEvent(event));
  };
  const finish = (event: PointerEvent) => {
    if (event.pointerId !== e.pointerId) return;
    target.removeEventListener('pointermove', move);
    target.removeEventListener('pointerup', finish);
    target.removeEventListener('pointercancel', finish);
    target.removeEventListener('lostpointercapture', finish);
    if (event.type === 'pointerup') ctx.commit();
  };
  target.addEventListener('pointermove', move);
  target.addEventListener('pointerup', finish);
  target.addEventListener('pointercancel', finish);
  target.addEventListener('lostpointercapture', finish);
}

export function SliderTrack(props: PartProps) {
  const ctx = SliderCtx.use();
  const { asChild, class: cls, className, ref, children, onPointerDown, ...rest } = props;

  function handlePointerDown(e: PointerEvent) {
    (onPointerDown as any)?.(e);
    startDrag(ctx, e);
  }

  const mergedRef = composeRefs(ref, (node: Element | null) => {
    if (ctx) ctx.trackRef.current = node as HTMLElement | null;
  });
  const fullClass = "krate-slider-track" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    'data-orientation': ctx?.orientation,
    'data-disabled': ctx?.disabled ? '' : undefined,
    onPointerDown: handlePointerDown,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export function SliderRange(props: PartProps) {
  const ctx = SliderCtx.use();
  const { asChild, class: cls, className, style, children, ...rest } = props;
  const fullClass = "krate-slider-range" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const spanStyle = () => {
    if (!ctx) return style;
    const vals = ctx.values();
    const span = ctx.max - ctx.min || 1;
    const pct = (v: number) => clamp(((v - ctx.min) / span) * 100, 0, 100);
    const start = vals.length > 1 ? pct(Math.min(...vals)) : 0;
    const end = 100 - pct(Math.max(...vals));
    const geom: Record<string, string> =
      ctx.orientation === 'vertical'
        ? ctx.inverted
          ? { top: start + '%', bottom: end + '%' }
          : { bottom: start + '%', top: end + '%' }
        : ctx.inverted
          ? { insetInlineEnd: start + '%', insetInlineStart: end + '%' }
          : { insetInlineStart: start + '%', insetInlineEnd: end + '%' };
    return typeof style === 'object' ? { ...geom, ...style } : geom;
  };
  const attrs = {
    ...rest,
    class: fullClass,
    'data-orientation': ctx?.orientation,
    'data-disabled': ctx?.disabled ? '' : undefined,
    style: spanStyle(),
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export function SliderThumb(props: PartProps) {
  const ctx = SliderCtx.use();
  const index = ctx ? ctx.nextThumbIndex() : 0;
  const { asChild, class: cls, className, style, onKeyDown, onPointerDown, children, ...rest } = props;

  function handleKeyDown(e: KeyboardEvent) {
    (onKeyDown as any)?.(e);
    if (e.defaultPrevented || !ctx || ctx.disabled) return;
    const current = ctx.values()[index] ?? ctx.min;
    const page = ctx.step * 10;
    const horizontal = e.key === 'ArrowLeft' || e.key === 'ArrowRight';
    const rtl = horizontal && ctx.orientation === 'horizontal' && getComputedStyle(e.currentTarget as Element).direction === 'rtl';
    const mult = ctx.inverted !== rtl ? -1 : 1;
    let next: number | null = null;
    if (e.key === 'Home') next = ctx.min;
    else if (e.key === 'End') next = ctx.max;
    else if (e.key === 'PageUp') next = current + page * mult;
    else if (e.key === 'PageDown') next = current - page * mult;
    else if (e.key === 'ArrowRight' || e.key === 'ArrowUp') next = current + ctx.step * mult;
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') next = current - ctx.step * mult;
    if (next !== null) {
      e.preventDefault();
      ctx.updateThumb(index, next, true);
    }
  }

  const val = () => ctx?.values()[index] ?? ctx?.min ?? 0;
  const pct = () => {
    if (!ctx) return 0;
    const span = ctx.max - ctx.min || 1;
    const p = clamp(((val() - ctx.min) / span) * 100, 0, 100);
    return ctx.inverted ? 100 - p : p;
  };
  const posStyle = () => {
    const p = pct() + '%';
    const geom: Record<string, string> = ctx?.orientation === 'vertical' ? { bottom: p } : { insetInlineStart: p };
    return typeof style === 'object' ? { ...geom, ...style } : geom;
  };

  const fullClass = "krate-slider-thumb" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    role: 'slider',
    tabIndex: ctx?.disabled ? undefined : 0,
    'aria-label': rest['aria-label'] ?? ctx?.label,
    'aria-valuemin': ctx?.min,
    'aria-valuemax': ctx?.max,
    'aria-valuenow': val(),
    'aria-orientation': ctx?.orientation,
    'data-orientation': ctx?.orientation,
    'data-disabled': ctx?.disabled ? '' : undefined,
    style: posStyle(),
    'aria-disabled': ctx?.disabled ? 'true' as const : undefined,
    onPointerDown: (event: PointerEvent) => {
      onPointerDown?.(event);
      startDrag(ctx, event, index);
    },
    onKeyDown: handleKeyDown,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export interface Slider {
  Root: typeof Slider;
  Track: typeof SliderTrack;
  Range: typeof SliderRange;
  Thumb: typeof SliderThumb;
}

Slider.Root = Slider;
Slider.Track = SliderTrack;
Slider.Range = SliderRange;
Slider.Thumb = SliderThumb;
