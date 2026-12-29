import { Slot } from '@krate/runtime';

export interface DirectionProviderProps {
  asChild?: boolean;
  dir: 'ltr' | 'rtl';
  children: any;
  class?: string;
}

/** Use the DOM direction so native controls and :dir() agree. */
export function DirectionProvider(props: DirectionProviderProps) {
  if (props.asChild) return <Slot dir={props.dir} class={props.class}>{props.children}</Slot>;
  return <div dir={props.dir} class={props.class}>{props.children}</div>;
}

DirectionProvider.Root = DirectionProvider;
