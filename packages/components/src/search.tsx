import { onCleanup, onMount } from '@krate/runtime';
import { createSearch, type SearchOptions } from '@krate/search';
import { CommandDialog } from './command/command-dialog';
import type { CommandSource } from '@krate/primitives/command';

export interface SearchProps extends SearchOptions {
  label?: string;
  placeholder?: string;
  shortcut?: string;
  class?: string;
  labels?: Record<string, string>;
}
export function Search(props: SearchProps) {
  const client = createSearch(props);
  let listening: (() => void) | undefined;
  function opened(open: boolean) {
    listening?.();
    listening = undefined;
    if (open) {
      listening = client.listen();
      void client.update('');
      void client.preload().catch(() => {});
    }
  }
  onMount(() => {
    onCleanup(() => listening?.());
  });
  const source: CommandSource = {
    items: () =>
      client.results().map((hit) => ({
        value: hit.id,
        group: props.labels?.[hit.source] || hit.source,
        label: hit.kind === 'link' && hit.section ? hit.title + ' / ' + hit.section : hit.title,
        href: hit.kind === 'link' ? hit.href : undefined,
      })),
    input: client.update,
    selected: client.selected,
    select: client.setSelected,
    failed: () => client.groups().some((g) => g.failed),
    retry: () => {
      void client.update(client.text());
    },
    status: () => {
      const groups = client.groups();
      if (groups.some((g) => g.failed)) return 'Some results are unavailable. ';
      if (groups.some((g) => g.pending)) return 'Searching…';
      const count = client.results().length;
      return count
        ? count + (count === 1 ? ' result' : ' results')
        : client.text()
          ? 'No results.'
          : 'Type to search.';
    },
  };
  return (
    <CommandDialog
      items={[]}
      class={props.class}
      shortcut={props.shortcut}
      label={props.label || 'Search'}
      placeholder={props.placeholder || 'Search…'}
      source={source}
      onOpenChange={opened}
      onSelect={client.run}
    >
      {props.label || 'Search'}
    </CommandDialog>
  );
}
