"use client";
import { useState, useSyncExternalStore } from 'react';
import { Slot } from 'radix-ui';

const never = () => () => {};

export function Support() {
  const client = useSyncExternalStore(never, () => 'innerWidth' in window, () => false);
  const [n, set] = useState(0);
  return <Slot.Root><button id="support" onClick={() => set(n + 1)}>{client ? 'browser' : 'server'} {n}</button></Slot.Root>;
}
