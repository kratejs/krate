"use client";
import { memo } from 'react';
import { Tooltip } from 'radix-ui';

// Unchanged on every update, before the children: Preact 10.24 then looks for
// the place of what follows, past any comment.
const Theme = memo(() => <i id="theme" />);

export function Providers({ children }: any) {
  return <><Theme /><Tooltip.Provider>{children}</Tooltip.Provider></>;
}
