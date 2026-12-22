---
title: Recipes
description: Working pieces to copy into an app - a list with create, edit and delete, a search kept in the URL, an empty state, a copy button, a photo upload and a dashboard.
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

## Photo upload

[`FileUpload`](/docs/reference/component-library/#file-upload) is a native file
input with a drop area, previews and checks. The form around it posts the files to a
server action, with or without JavaScript:

```tsx
// src/pages/upload.tsx
import { FileUpload } from "@krate/components";
import { useActionState } from "react";
import { uploadPhotos, type UploadState } from "../actions/photos";

const start: UploadState = {};

export default function Upload() {
  const [state, upload, pending] = useActionState(uploadPhotos, start, "/upload/");
  return (
    <main>
      <h1>Photos</h1>
      <form action={upload} encType="multipart/form-data">
        <FileUpload
          name="photos"
          multiple
          accept="image/png,image/jpeg,image/webp"
          maxSize={2 * 1024 * 1024}
          maxFiles={4}
          description="Up to 4 images of 2 MB"
        />
        <button disabled={pending}>{pending ? "Uploading" : "Upload"}</button>
      </form>
      <p role="status">{state.error ?? state.message}</p>
    </main>
  );
}
```

The action checks everything again, because a request need not come from the form:

```ts
// src/actions/photos.ts
"use server";

import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

const folder = join(process.cwd(), "uploads");
const types: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/webp": "webp" };
const maxSize = 2 * 1024 * 1024;

export interface UploadState {
  message?: string;
  error?: string;
}

export async function uploadPhotos(_previous: UploadState, form: FormData): Promise<UploadState> {
  const files = form.getAll("photos").filter((f): f is File => f instanceof File && f.size > 0);
  if (files.length === 0) return { error: "Choose at least one photo" };
  if (files.length > 4) return { error: "No more than 4 photos" };
  const bad = files.find((f) => !types[f.type] || f.size > maxSize);
  if (bad) return { error: `${bad.name} is not a PNG, JPEG or WebP image of up to 2 MB` };

  await mkdir(folder, { recursive: true });
  for (const file of files) {
    // A name of our own: never the one the visitor sent.
    const name = `${crypto.randomUUID()}.${types[file.type]}`;
    await writeFile(join(folder, name), new Uint8Array(await file.arrayBuffer()));
  }
  return { message: files.length === 1 ? "1 photo saved" : `${files.length} photos saved` };
}
```

A request may have 1 MB unless the config says otherwise:

```ts
// krate.config.ts
export default {
  // Four photos of 2 MB and the rest of the form. The default is 1 MB.
  server: { maxBodySize: 9 * 1024 * 1024 },
};
```

- `encType` is for a browser without JavaScript, which would send only the file names.
  The answer then appears in a notice at the top of the form.
- The type a browser sends is only a claim. Before you show uploads to others, decode
  them with an image library, and serve them from a folder or a host of their own.
- A platform function has no disk that stays. Write to object storage there, and
  mind the platform's own limit on the size of a request.
- For a progress bar, send the files yourself: see
  [File upload](/docs/reference/component-library/#file-upload).

## Dashboard

A layout with the [app sidebar](/docs/reference/component-library/#app-sidebar), an
overview, a list and a page per entry. The layout asks for the user, so every page
under `dashboard/` is behind the login:

```ts
// src/lib/session.ts
import { cookies, redirect } from "@krate/runtime/server";

/** The signed-in user; sends everyone else to the login page. */
export async function requireUser(): Promise<{ name: string }> {
  const name = (await cookies()).get("user")?.value;
  if (!name) redirect("/login/");
  return { name };
}
```

```tsx
// src/pages/dashboard/_layout.tsx
import { Icon } from "@krate/runtime";
import { Sidebar } from "@krate/components";
import type { ReactNode } from "react";
import { requireUser } from "../../lib/session";

export default async function DashboardLayout({ children }: { children: ReactNode }) {
  const user = await requireUser();
  return (
    <Sidebar.Layout>
      <Sidebar>
        <Sidebar.Header>Acme</Sidebar.Header>
        <Sidebar.Content>
          <Sidebar.Group label="Shop">
            <Sidebar.Item href="/dashboard/" icon={<Icon name="lucide:house" />} exact>
              Overview
            </Sidebar.Item>
            <Sidebar.Item href="/dashboard/orders/" icon={<Icon name="lucide:package" />}>
              Orders
            </Sidebar.Item>
          </Sidebar.Group>
        </Sidebar.Content>
        <Sidebar.Footer>
          <span className="krate-sidebar-text">{user.name}</span>
        </Sidebar.Footer>
      </Sidebar>
      <Sidebar.Inset>
        <header>
          <Sidebar.Trigger />
        </header>
        <main>{children}</main>
      </Sidebar.Inset>
    </Sidebar.Layout>
  );
}
```

```ts
// src/lib/orders.ts
export interface Order {
  id: string;
  customer: string;
  total: number;
  state: "open" | "paid";
}

// Stands in for your database.
const orders: Order[] = [
  { id: "1042", customer: "Ada", total: 48, state: "open" },
  { id: "1041", customer: "Grace", total: 120, state: "paid" },
  { id: "1040", customer: "Linus", total: 32, state: "paid" },
];

export async function listOrders(): Promise<Order[]> {
  return orders;
}

export async function findOrder(id: string): Promise<Order | undefined> {
  return orders.find((order) => order.id === id);
}
```

```tsx
// src/pages/dashboard/index.tsx
import { Card } from "@krate/components";
import { listOrders } from "../../lib/orders";

export const dynamic = "force-dynamic";

export default async function Overview() {
  const orders = await listOrders();
  const paid = orders.filter((order) => order.state === "paid");
  const revenue = paid.reduce((sum, order) => sum + order.total, 0);
  return (
    <>
      <h1>Overview</h1>
      <div className="stats">
        <Card title="Revenue" titleAs="h2">
          ${revenue}
        </Card>
        <Card title="Open orders" titleAs="h2">
          {orders.length - paid.length}
        </Card>
      </div>
    </>
  );
}
```

```tsx
// src/pages/dashboard/orders/index.tsx
import { Badge, Table } from "@krate/components";
import { Link } from "@krate/runtime";
import { listOrders } from "../../../lib/orders";

export const dynamic = "force-dynamic";

export default async function Orders() {
  const orders = await listOrders();
  return (
    <>
      <h1>Orders</h1>
      <Table>
        <Table.Header>
          <Table.Row>
            <Table.Head>Order</Table.Head>
            <Table.Head>Customer</Table.Head>
            <Table.Head>State</Table.Head>
          </Table.Row>
        </Table.Header>
        <Table.Body>
          {orders.map((order) => (
            <Table.Row key={order.id}>
              <Table.Cell>
                <Link href={`/dashboard/orders/${order.id}/`}>{order.id}</Link>
              </Table.Cell>
              <Table.Cell>{order.customer}</Table.Cell>
              <Table.Cell>
                <Badge>{order.state}</Badge>
              </Table.Cell>
            </Table.Row>
          ))}
        </Table.Body>
      </Table>
    </>
  );
}
```

```tsx
// src/pages/dashboard/orders/[id].tsx
import { notFound } from "@krate/runtime/server";
import { findOrder } from "../../../lib/orders";

export const dynamic = "force-dynamic";

export default async function OrderPage({ params }: { params: Promise<{ id: string }> }) {
  const order = await findOrder((await params).id);
  if (!order) notFound();
  return (
    <>
      <h1>Order {order.id}</h1>
      <p>
        {order.customer} pays ${order.total}
      </p>
    </>
  );
}
```

```css
/* In your stylesheet */
.krate-sidebar-layout main {
  padding: 1.5rem;
}

.stats {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr));
  gap: 1rem;
}
```

- The router marks the sidebar's current entry; `exact` keeps Overview from being
  marked on the pages below it.
- `force-dynamic` renders the pages for each request, so the numbers are current.
- The cookie stands in for your login: a visitor can write any name into it. Use
  [Authentication](/docs/features/authentication/), and check the user in each
  server action too, because an action can be called without the page.
- `notFound()` answers 404 with your 404 page for an order that does not exist.

## Related

- [Server Actions](/docs/guides/server-actions/)
- [Data Fetching](/docs/features/data-fetching/)
- [Router hooks](/docs/reference/runtime-api/#router-hooks)
