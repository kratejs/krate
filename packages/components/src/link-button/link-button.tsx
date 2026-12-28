import './link-button.css';

export interface LinkButtonProps {
  children?: any;
  href?: string;
  variant?: 'primary' | 'secondary' | 'outline' | 'ghost' | 'destructive';
  size?: 'sm' | 'md' | 'lg';
  icon?: string;
  iconPosition?: 'left' | 'right';
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
  target?: string;
  rel?: string;
}

/** A `<Link>` that looks like a button: it navigates without a page load. */
export function LinkButton(props: LinkButtonProps) {
  var children = props.children || "";
  var href = props.href || "#";
  var variant = props.variant || "primary";
  var size = props.size || "md";
  var icon = props.icon || "";
  var iconPosition = props.iconPosition || "left";

  var className = "krate-link-button krate-link-button-" + variant + " krate-link-button-" + size;
  if (props.class) className += " " + props.class;
  if (props.className) className += " " + props.className;

  return (
    <Link class={className} href={href} id={props.id} target={props.target} rel={props.rel} prefetch={false}>
      {icon !== "" && iconPosition === "left" ? <Icon name={icon} /> : null}
      <span>{children}</span>
      {icon !== "" && iconPosition === "right" ? <Icon name={icon} /> : null}
    </Link>
  );
}
