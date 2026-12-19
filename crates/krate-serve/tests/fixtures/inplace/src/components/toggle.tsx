'use client';
import { useMode } from 'mode-kit';
export function ModeToggle() {
  const { mode, setMode } = useMode();
  return <button id="toggle" onClick={() => setMode(mode === 'day' ? 'night' : 'day')}>mode {mode}</button>;
}
