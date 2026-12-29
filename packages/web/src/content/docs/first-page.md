---
title: Your First Page
description: Add an interactive reading counter to a Krate page with useState.
---

# Your First Page

Create `src/pages/books.tsx` in the React starter. The shared layout already
provides a header and a main region, so the page only needs the counter.

```tsx {5,10}
// src/pages/books.tsx
import { useState } from "react";

export default function Books() {
  const [finished, setFinished] = useState(0);

  return (
    <section className="reading-list">
      <h1>My reading list</h1>
      <p aria-live="polite">Books finished: {finished}</p>
      <button type="button" onClick={() => setFinished(n => n + 1)}>
        Finished a book
      </button>
    </section>
  );
}
```

## Try the counter

Open `/books` on your dev server. Click **Finished a book** twice. The count
should read **2**. Reload the page and it returns to **0** because the count
lives in page state.

Krate renders the initial value into HTML. It compiles `useState` into a
[signal](/docs/core-concepts/reactivity/) so the click updates the count
without replacing the page.
