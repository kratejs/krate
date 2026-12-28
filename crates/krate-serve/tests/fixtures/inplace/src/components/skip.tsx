'use client';
const client = typeof window !== 'undefined';
export function SkipIn({ children }: any) { return <div id="skip">{client ? <p id="instead-a">client a</p> : children}</div>; }
export function SkipOut({ children }: any) { return client ? <p id="instead-b">client b</p> : children; }
