---
title: Project Structure
description: Find the files that control routes, shared layout and styles in the React starter.
---

# Project Structure

Open the `reading-list` folder in your editor. These are the files you'll use.

```text
reading-list/
  krate.config.ts
  package.json
  public/
  src/
    pages/
      _layout.tsx
      index.tsx
      about.tsx
      404.tsx
    styles/
      global.css
```

## Follow a page request

When you open `/about`, Krate renders `src/pages/about.tsx` inside the
`{children}` slot in `_layout.tsx`. The layout supplies the header, navigation
and footer. It also imports `global.css`, so those styles apply to both Home
and About.

Put a new route in `src/pages/`. Put a reusable component outside that folder,
for example in `src/components/`, so it doesn't become a route of its own.

## Find the build settings

`package.json` defines the commands you run with npm. [Krate configuration](/docs/configuration/)
lives in `krate.config.ts`. The defaults work for this project.

Files in `public/` are served from the site root. For example, the layout
refers to `public/favicon.svg` as `/favicon.svg`.
