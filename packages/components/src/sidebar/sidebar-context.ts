import { createContext } from '@krate/runtime';

/** What the provider tells the sidebar and its trigger. */
export const SidebarCtx = createContext<{ id: string; storageKey: string }>({ id: 'krate-sidebar', storageKey: 'krate-sidebar' });
