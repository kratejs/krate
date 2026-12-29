import { Slot as RuntimeSlot, Slottable as RuntimeSlottable, createSlot, createSlottable } from '@krate/runtime';

export function Slot(props: Record<string, unknown> & { children?: any }) {
  const { children, ...attributes } = props;
  return <RuntimeSlot {...attributes}>{children}</RuntimeSlot>;
}

export function Slottable(props: { children?: any }) {
  return RuntimeSlottable(props);
}

export { createSlot, createSlottable };

Slottable.__krateSlottable = true;
Slot.Root = Slot;
Slot.Slottable = Slottable;
