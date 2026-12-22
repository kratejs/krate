import './empty-state.css';

export interface EmptyStateProps {
  icon?: string;
  title: string;
  description?: string;
  action?: any;
  id?: string;
  class?: string;
  className?: string;
  children?: any;
}

export function EmptyState(props: EmptyStateProps) {
  return (
    <div class={"krate-empty-state" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} id={props.id}>
      {props.icon ? (
        <span class="krate-empty-state-icon" aria-hidden="true">
          <Icon name={props.icon} width="24" height="24" />
        </span>
      ) : null}
      <p class="krate-empty-state-title">{props.title}</p>
      {props.description ? <p class="krate-empty-state-description">{props.description}</p> : null}
      {props.children}
      {props.action ? <div class="krate-empty-state-action">{props.action}</div> : null}
    </div>
  );
}
