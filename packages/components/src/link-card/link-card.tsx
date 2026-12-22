import './link-card.css';

export interface LinkCardProps {
  title?: string;
  href?: string;
  icon?: string;
  children?: any;
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
}

export function LinkCard(props: LinkCardProps) {
  var title = props.title || "";
  var href = props.href || "#";
  var icon = props.icon || "";
  return (
    <Link prefetch={false} class={"krate-link-card" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} href={href} id={props.id}>
      <div class="krate-link-card-content">
        <div class="krate-link-card-title">{title}</div>
        <div class="krate-link-card-description">{props.children}</div>
      </div>
      {icon !== "" ? <Icon class="krate-link-card-icon" name={icon} height="16" width="16" /> : null}
    </Link>
  );
}
