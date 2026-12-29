export interface AccessibleIconProps {
  label: string;
  children: any;
}

export function AccessibleIcon(props: AccessibleIconProps) {
  return (
    <span role="img" aria-label={props.label}>
      <span aria-hidden="true">{props.children}</span>
    </span>
  );
}
