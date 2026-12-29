---
title: Style Your First Page
description: Style the reading counter with a stylesheet scoped to the page.
---

# Style Your First Page

The starter imports its global stylesheet in the layout. Use a CSS Module
to keep the reading list's styles local to the page.

## Add a module

Create `src/styles/books.module.css`.

```css
.list {
  max-width: 32rem;
  margin: 3rem auto;
  padding: 1.5rem;
  border: 1px solid currentColor;
  border-radius: 1rem;
}

.list button {
  padding: 0.65rem 1rem;
  border: 0;
  border-radius: 0.5rem;
  background: #9a3412;
  color: white;
  cursor: pointer;
}
```

## Apply it to the page

Add this import alongside `useState` in `src/pages/books.tsx`.

```tsx
import styles from "../styles/books.module.css";
```

Replace the opening `<section className="reading-list">` with
`<section className={styles.list}>`. Save and open Books. The counter should
sit inside a rounded border with an orange button. The navigation and About
page should look the same as before.

See [CSS and Tailwind](/docs/core-concepts/styling/) for other styling options.
