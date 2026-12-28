export interface OverlayBridgeProps {
  /** Controlled open state. Undefined leaves the overlay uncontrolled. */
  open?: boolean;
  value?: string;
  onValueChange?: (value: string) => void;
  /** Called with the new state whenever the overlay opens or closes. */
  onOpenChange?: (open: boolean) => void;
}

/** Connects an opt-in controlled prop or callback to the scope keyboard helper. */
export function OverlayBridge(props: OverlayBridgeProps) {
  return (
    <span
      class="krate-overlay-bridge"
      hidden
      data-kzo="true"
      data-kvalue={props.value}
      data-kopen={props.open === undefined ? undefined : props.open ? 'open' : 'closed'}
      {...({
        onToggle: (e: any) => {
          const d = (e.nativeEvent || e).detail;
          if (props.onValueChange && d) props.onValueChange(d.value);
          if (props.onOpenChange) props.onOpenChange(!!(d && d.open));
        },
      } as any)}
    />
  );
}
