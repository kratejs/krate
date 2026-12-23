import './avatar.css';
import { createSignal } from '@krate/runtime';

export interface AvatarProps {
  children?: any;
  src?: string;
  alt?: string;
  fallback?: string;
  size?: 'sm' | 'md' | 'lg';
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
}

/** An image, or the initials in `fallback`. Without `src` it needs no JavaScript. */
export function Avatar(props: AvatarProps) {
  const { src, alt, fallback, size, class: cls, className, id } = props;
  const text = fallback || "?";
  return (
    <span class={"krate-avatar krate-avatar-" + (size || "md") + (cls ? " " + cls : "") + (className ? " " + className : "")} id={id}>
      {src ? <AvatarImage src={src} alt={alt || ""} fallback={text} /> : <span class="krate-avatar-fallback">{text}</span>}
    </span>
  );
}

/** The image, replaced by the fallback when it does not load. */
function AvatarImage(props: { src: string; alt: string; fallback: string }) {
  const [failed, setFailed] = createSignal(false);
  return failed() ? (
    <span class="krate-avatar-fallback">{props.fallback}</span>
  ) : (
    <img class="krate-avatar-image" src={props.src} alt={props.alt} onError={() => setFailed(true)} />
  );
}
