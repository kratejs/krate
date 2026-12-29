import { Slot } from '@krate/runtime';
import { StatefulAvatar, AvatarImage, AvatarFallback, type ImageLoadingStatus, type AvatarImageProps, type AvatarFallbackProps } from './avatar-parts';

export { AvatarImage, AvatarFallback };
export type { ImageLoadingStatus, AvatarImageProps, AvatarFallbackProps };

export interface AvatarProps {
  asChild?: boolean;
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

/** An image, or the initials in `fallback`. Without `src` or `Avatar.Image`, it needs no JavaScript. */
export function Avatar(props: AvatarProps) {
  const { asChild, src, fallback, size, class: cls, className, id } = props;
  const fullClass = "krate-avatar krate-avatar-" + (size || "md") + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (!props.children && !src) {
    const text = fallback || "?";
    if (asChild) return <Slot class={fullClass} id={id}><span class="krate-avatar-fallback">{text}</span></Slot>;
    return (
      <span class={fullClass} id={id}>
        <span class="krate-avatar-fallback">{text}</span>
      </span>
    );
  }
  return <StatefulAvatar {...props} />;
}

export interface Avatar {
  Root: typeof Avatar;
  Image: typeof AvatarImage;
  Fallback: typeof AvatarFallback;
}

Avatar.Root = Avatar;
Avatar.Image = AvatarImage;
Avatar.Fallback = AvatarFallback;
