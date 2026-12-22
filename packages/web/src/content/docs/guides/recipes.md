---
title: Recipes
description: Working pieces to copy into an app - a list with create, edit and delete, a search kept in the URL, an empty state and a copy button.
---

# Recipes

Each recipe is complete: copy the files and change the names.

## Create, edit and delete with server actions

A page rendered per request reads the list, and plain forms change it. It works
before the JavaScript has loaded, and without any.

The data access is an ordinary module that only server code imports:

```ts
// src/lib/notes.ts
export interface Note {
  id: string;
  title: string;
}

// Stands in for your database: it is gone when the server restarts.
const store = globalThis as typeof globalThis & { notes?: Map<string, Note> };
const notes = (store.notes ??= new Map());

export async function listNotes(): Promise<Note[]> {
  return [...notes.values()];
}

export async function saveNote(note: Note): Promise<void> {
  notes.set(note.id, note);
}

export async function removeNote(id: string): Promise<void> {
  notes.delete(id);
}
```

The actions check what they are sent, write, and say which page changed:

```ts
// src/actions/notes.ts
"use server";

import { revalidatePath } from "@krate/runtime/cache";
import { removeNote, saveNote } from "../lib/notes";

function titleOf(form: FormData): string {
  const title = String(form.get("title") ?? "").trim();
  if (!title || title.length > 200) throw new Error("A title has 1 to 200 characters");
  return title;
}

export async function createNote(form: FormData): Promise<void> {
  await saveNote({ id: crypto.randomUUID(), title: titleOf(form) });
  revalidatePath("/notes/");
}

export async function renameNote(id: string, form: FormData): Promise<void> {
  await saveNote({ id, title: titleOf(form) });
  revalidatePath("/notes/");
}

export async function deleteNote(id: string): Promise<void> {
  await removeNote(id);
  revalidatePath("/notes/");
}
```

```tsx
// src/pages/notes.tsx
import { createNote, deleteNote, renameNote } from "../actions/notes";
import EmptyState from "../components/EmptyState";
import { listNotes } from "../lib/notes";

export const dynamic = "force-dynamic";

export default async function Notes() {
  const notes = await listNotes();
  return (
    <main>
      <h1>Notes</h1>
      <form action={createNote}>
        <input name="title" aria-label="New note" required maxLength={200} />
        <button>Add</button>
      </form>
      {notes.length === 0 ? (
        <EmptyState title="No notes yet">Add the first one above.</EmptyState>
      ) : (
        <ul>
          {notes.map((note) => (
            <li key={note.id}>
              <form action={renameNote.bind(null, note.id)}>
                <input name="title" aria-label="Title" defaultValue={note.title} required maxLength={200} />
                <button>Save</button>
              </form>
              <form action={deleteNote.bind(null, note.id)}>
                <button aria-label={`Delete ${note.title}`}>Delete</button>
              </form>
            </li>
          ))}
        </ul>
      )}
    </main>
  );
}
```

- Every function a `"use server"` module exports can be called by anyone who can
  reach the site. Check the input and the user's rights in each one, and keep reads
  such as `listNotes` out of that module: the page imports them directly.
- `renameNote.bind(null, note.id)` gives each row's form its own id.
- The new-note field is emptied once the action succeeds. `revalidatePath` refreshes
  the list in place, so nothing reloads.
- An error an action throws goes to the nearest error boundary. To show it next to
  the field, return it and read it with
  [`useActionState`](/docs/guides/server-actions/#useactionstate).

## Search with its state in the URL

The search text lives in the address, so a filtered list can be linked, and
reloading or going back keeps it.

```tsx
// src/pages/products.tsx
import { useRouter, useSearchParams } from "@krate/runtime";
import EmptyState from "../components/EmptyState";

const products = ["Green tea", "Black tea", "Coffee"];

export default function Products() {
  const router = useRouter();
  const query = useSearchParams().get("q") ?? "";
  const found = products.filter((p) => p.toLowerCase().includes(query.toLowerCase()));

  function search(text: string) {
    const url = text ? `?q=${encodeURIComponent(text)}` : "/products/";
    router.replace(url, { scroll: false });
  }

  return (
    <main>
      <h1>Products</h1>
      <input type="search" aria-label="Search products" value={query} onChange={(e) => search(e.currentTarget.value)} />
      {found.length > 0 ? (
        <ul>
          {found.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      ) : (
        <EmptyState title={`Nothing found for "${query}"`}>
          <button type="button" onClick={() => search("")}>
            Clear the search
          </button>
        </EmptyState>
      )}
    </main>
  );
}
```

- The page is static: a new query changes only the address and what
  `useSearchParams()` returns. The box keeps the focus, and nothing is requested.
- `replace` keeps the history short. Use `push` for steps a visitor may want to go
  back through, such as pages of a list.
- `scroll: false` keeps the scroll position.
- The first HTML shows the whole list, because a static page has no query. For
  results that come from a server, make the page `dynamic = "force-dynamic"` and
  read `searchParams`; the box still keeps the focus.

## Empty state

```tsx
// src/components/EmptyState.tsx
import type { ReactNode } from "react";

export default function EmptyState({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty" role="status">
      <p>
        <strong>{title}</strong>
      </p>
      <p>{children}</p>
    </div>
  );
}
```

The two recipes above use it for the two cases that need different words: nothing
exists yet (say how to add the first one), and nothing matches (offer to clear the
search). `role="status"` lets a screen reader announce it when it replaces a list.

## Copy button

```tsx
// src/components/CopyButton.tsx
import { useEffect, useState } from "react";

export default function CopyButton({ text }: { text: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");

  useEffect(() => {
    if (state === "idle") return;
    const timer = setTimeout(() => setState("idle"), 2000);
    return () => clearTimeout(timer);
  }, [state]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setState("copied");
    } catch {
      setState("failed");
    }
  }

  return (
    <button type="button" onClick={copy}>
      <span aria-live="polite">
        {state === "copied" ? "Copied" : state === "failed" ? "Press Ctrl+C" : "Copy"}
      </span>
    </button>
  );
}
```

```tsx
<code>npm create krate-app@latest</code> <CopyButton text="npm create krate-app@latest" />
```

`navigator.clipboard` exists only on HTTPS and `localhost`, and the browser may
refuse it, so the button has a failed state. The label sits in an `aria-live`
region: a screen reader hears "Copied".

## Related

- [Server Actions](/docs/guides/server-actions/)
- [Data Fetching](/docs/features/data-fetching/)
- [Router hooks](/docs/reference/runtime-api/#router-hooks)
