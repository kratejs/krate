import { createPortal } from '@krate/runtime/react';

export interface PortalProps {
  container?: Element | DocumentFragment;
  children: any;
}

export function Portal(props: PortalProps) {
  if (typeof document === 'undefined') return null;
  return <>{createPortal(props.children, props.container || document.body)}</>;
}
