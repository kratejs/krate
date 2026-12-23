import '../button/button.css';
import '../visually-hidden/visually-hidden.css';
import './copy-button.css';
import { createSignal, onCleanup } from '@krate/runtime';
import { copyText } from './copy-text';

export interface CopyButtonProps {
  value: string;
  label?: string;
  copiedLabel?: string;
  iconOnly?: boolean;
  variant?: 'secondary' | 'outline' | 'ghost';
  size?: 'sm' | 'md' | 'lg';
  disabled?: boolean;
  onCopy?: (value: string) => void;
  id?: string;
  class?: string;
  className?: string;
}

export function CopyButton(props: CopyButtonProps) {
  var [copied, setCopied] = createSignal(false);
  var timer: ReturnType<typeof setTimeout> | undefined;
  var label = props.label || "Copy";
  var copiedLabel = props.copiedLabel || "Copied";
  onCleanup(function () {
    clearTimeout(timer);
  });

  async function copy() {
    var value = props.value;
    if (!(await copyText(value))) return;
    clearTimeout(timer);
    setCopied(true);
    timer = setTimeout(function () { setCopied(false); }, 2000);
    if (props.onCopy) props.onCopy(value);
  }

  // The status is beside the button: what is inside one is only its name, and
  // screen readers do not announce a change there.
  return (
    <>
      <button
        class={"krate-button krate-copy-button krate-button-" + (props.variant || "outline") + " krate-button-" + (props.iconOnly ? "icon" : props.size || "sm") + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")}
        type="button"
        id={props.id}
        disabled={props.disabled}
        data-copied={copied() ? "true" : undefined}
        aria-label={props.iconOnly ? label : undefined}
        onClick={copy}
      >
        <Icon name="lucide:copy" width="14" height="14" class="krate-copy-button-copy" />
        <Icon name="lucide:check" width="14" height="14" class="krate-copy-button-done" />
        {props.iconOnly ? null : <span>{copied() ? copiedLabel : label}</span>}
      </button>
      <span class="krate-visually-hidden" role="status">{copied() ? copiedLabel : ""}</span>
    </>
  );
}
