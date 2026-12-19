'use client';
import { Tooltip } from 'radix-ui';
import { CountProvider, BumpButton } from './count';
export function Providers({ children }: { children: any }) {
  return <CountProvider><Tooltip.Provider delayDuration={150}><BumpButton />{children}</Tooltip.Provider></CountProvider>;
}
