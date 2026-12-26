"use client";
import { useState } from 'react';
import { Slot } from 'radix-ui';

export function Count({ id, children }: any) {
  const [n, set] = useState(0);
  return <tr id={id} onClick={() => set(n + 1)}><td>{n}</td>{children}</tr>;
}
export function Radix({ id }: any) {
  const [n, set] = useState(0);
  return <Slot.Root><tr id={id} onClick={() => set(n + 1)}><td>{n}</td></tr></Slot.Root>;
}
export function Some({ children }: any) {
  const [open, set] = useState(true);
  return <tbody id="some" onClick={() => set(!open)}>{open ? children : null}</tbody>;
}
