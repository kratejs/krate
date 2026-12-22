import './slider.css';
import type { NativeInputProps } from '../native';

/** Every attribute and event of `<input>` is accepted and put on the element. */
export interface SliderProps extends NativeInputProps {
  min?: number | string;
  max?: number | string;
  step?: number | string;
  defaultValue?: number | string;
  /** Accessible name. */
  label?: string;
  /**
   * Runs on every value change while the handle moves, as in React. Opt-in: a
   * Slider that passes no handler stays script-free.
   */
  onChange?: NativeInputProps['onChange'];
}

/**
 * Slider. Uses the native `<input type="range">`, so it needs no JavaScript and
 * keeps full keyboard/assistive support and form submission. Passing `onChange`
 * or `onInput` hydrates that one slider; the others stay static.
 */
export function Slider(props: SliderProps) {
  const { label, min, max, step, value, defaultValue, class: cls, className, ...rest } = props;
  return (
    <input
      aria-label={label}
      {...rest}
      type="range"
      class={"krate-slider" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      min={min === undefined ? 0 : min}
      max={max === undefined ? 100 : max}
      step={step === undefined ? 1 : step}
      value={value !== undefined ? value : defaultValue === undefined ? 0 : defaultValue}
    />
  );
}
