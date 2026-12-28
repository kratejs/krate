import { createContext, Slot } from '@krate/runtime';
import type { PartProps } from '../foundation/core';

interface ProgressContextValue {
  value: number | null;
  max: number;
  state: 'indeterminate' | 'loading' | 'complete';
}

const ProgressCtx = createContext<ProgressContextValue | null>(null);

export interface ProgressProps extends PartProps {
  value?: number | null;
  max?: number;
  label?: string;
  getValueLabel?: (value: number, max: number) => string;
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
  children?: any;
}

function progressState(value: number | null | undefined, max: number): 'indeterminate' | 'loading' | 'complete' {
  if (value == null) return 'indeterminate';
  return value >= max ? 'complete' : 'loading';
}

/**
 * Progress indicator. Uses the native `<progress>` element with zero JavaScript
 * when rendered without children. Compose with `Progress.Indicator` for custom
 * progress bars with Radix state attributes (`data-state`, `data-value`, `data-max`).
 */
export function Progress(props: ProgressProps) {
  const { asChild, value, max = 100, label, getValueLabel, class: cls, className, id, ...rest } = props;
  const fullClass = "krate-progress" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const state = progressState(value, max);

  if (!('children' in props) && !asChild) {
    return (
      <progress
        {...rest}
        class={fullClass}
        id={id}
        value={value ?? undefined}
        max={max}
        aria-label={label}
        data-state={state}
        data-value={value ?? undefined}
        data-max={max}
      />
    );
  }

  const valueText =
    value != null
      ? getValueLabel
        ? getValueLabel(value, max)
        : `${Math.round((value / max) * 100)}%`
      : undefined;

  const attrs = {
    ...rest,
    class: fullClass,
    id,
    role: 'progressbar',
    'aria-label': label,
    'aria-valuemin': 0,
    'aria-valuemax': max,
    'aria-valuenow': value ?? undefined,
    'aria-valuetext': valueText,
    'data-state': state,
    'data-value': value ?? undefined,
    'data-max': max,
  };

  return (
    <ProgressCtx.Provider value={{ value: value ?? null, max, state }}>
      {asChild ? <Slot {...attrs}>{props.children}</Slot> : <div {...attrs}>{props.children}</div>}
    </ProgressCtx.Provider>
  );
}

export function ProgressIndicator(props: PartProps) {
  const ctx = ProgressCtx.use();
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-progress-indicator" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    'data-state': ctx?.state,
    'data-value': ctx?.value ?? undefined,
    'data-max': ctx?.max,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface Progress {
  Root: typeof Progress;
  Indicator: typeof ProgressIndicator;
}

Progress.Root = Progress;
Progress.Indicator = ProgressIndicator;
