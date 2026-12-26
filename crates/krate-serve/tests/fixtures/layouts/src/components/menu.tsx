"use client";
import { DropdownMenu as M } from 'radix-ui';
import { Link } from '@krate/runtime';

export function Menu() {
  return (
    <M.Root>
      <M.Trigger id="menu">Menu</M.Trigger>
      <M.Portal>
        <M.Content id="content"><M.Item asChild><Link id="menu-rows" href="/rows">Rows</Link></M.Item></M.Content>
      </M.Portal>
    </M.Root>
  );
}
