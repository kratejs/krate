import { Tooltip } from 'radix-ui';
export function Tip({ id }: { id: string }) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger id={id + '-trigger'}>{id}</Tooltip.Trigger>
      <Tooltip.Portal><Tooltip.Content id={id + '-content'}>{id} tip</Tooltip.Content></Tooltip.Portal>
    </Tooltip.Root>
  );
}
