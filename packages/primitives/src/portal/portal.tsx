import { createPortal } from 'react-dom';

export interface PortalProps {
  container?: Element | DocumentFragment;
  children: any;
}

export function Portal(props: PortalProps) {
  return <>{createPortal(props.children, props.container || document.body)}</>;
}
