import { Head, Slot, createSignal } from '@krate/runtime';

import type { NativeButtonProps } from '../native';

export interface ToggleProps extends Omit<NativeButtonProps, 'size'> {
  asChild?: boolean;
  pressed?: boolean;
  defaultPressed?: boolean;
  onPressedChange?: (pressed: boolean) => void;
  variant?: 'default' | 'outline';
  size?: 'sm' | 'md' | 'lg';
  children?: any;
  /** Accessible name when the children are only an icon. */
  label?: string;
  id?: string;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function Toggle(props: ToggleProps) {
  const { pressed, defaultPressed, onPressedChange, onClick, asChild, label, variant, size, class: cls, className, children, ...rest } = props;
  if (!asChild && pressed === undefined && !onPressedChange && !onClick) {
    return <>
      <Head><script data-krate-once="krate-toggle" data-krate-boot="" dangerouslySetInnerHTML={{ __html: toggleScript }} /></Head>
      <button type="button" aria-label={label} {...rest} class={"krate-toggle" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        data-krate-toggle="" data-variant={variant || 'default'} data-size={size || 'md'}
        aria-pressed={defaultPressed ? 'true' : 'false'} data-state={defaultPressed ? 'on' : 'off'}>{children}</button>
    </>;
  }
  return <SignalToggle {...props} />;
}

const toggleScript = `if(!window.__krateToggle){
window.__krateToggle=1;
document.addEventListener("click",function(e){
var b=e.target.closest("button[data-krate-toggle]");
if(!b||e.defaultPrevented||b.disabled)return;
var on=b.getAttribute("aria-pressed")!=="true";
b.setAttribute("aria-pressed",String(on));
b.dataset.state=on?"on":"off";
});
}`;

function SignalToggle(props: ToggleProps) {
  const { pressed, defaultPressed, onPressedChange, onClick, asChild, label, variant, size, class: cls, className, children, ...rest } = props;
  const [local, setLocal] = createSignal(!!defaultPressed);
  function active() { return pressed === undefined ? local() : pressed; }
  function toggle(e: MouseEvent) {
    if (onClick) onClick(e as Parameters<typeof onClick>[0]);
    if (e.defaultPrevented || props.disabled) return;
    const next = !active();
    if (pressed === undefined) setLocal(next);
    if (onPressedChange) onPressedChange(next);
  }
  const classes = "krate-toggle" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot aria-label={label} {...rest} class={classes} data-variant={variant || 'default'} data-size={size || 'md'}
    aria-pressed={active() ? "true" : "false"} data-state={active() ? "on" : "off"} onClick={toggle}>{children}</Slot>;
  return <button type="button" aria-label={label} {...rest} class={classes} data-variant={variant || 'default'} data-size={size || 'md'}
    aria-pressed={active() ? "true" : "false"} data-state={active() ? "on" : "off"} onClick={toggle}>{children}</button>;
}

Toggle.Root = Toggle;
