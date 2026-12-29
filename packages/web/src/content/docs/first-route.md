---
title: Add a Navigation Link
description: Link the reading list from the shared navigation and test direct visits.
---

# Add a Navigation Link

The file `src/pages/books.tsx` created the route `/books`. Give readers a
way to reach it from the rest of the site.

## Add a navigation link

In `src/pages/_layout.tsx`, find the navigation containing Home and About.
Add Books alongside them.

```tsx
<nav className="site-nav">
  <Link href="/">Home</Link>
  <Link href="/books">Books</Link>
  <Link href="/about">About</Link>
</nav>
```

Krate recognises [Link](/docs/features/built-in-components/) without an import.
The shared layout puts the new link on every page it wraps.

## Test both ways in

Open Home, choose **Books**, then use the browser's Back button. You should
return to Home. Paste the Books address into a new tab to check a direct visit.

For a detail page per book, see [dynamic routes](/docs/core-concepts/routing/).
