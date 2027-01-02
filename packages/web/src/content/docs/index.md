---
title: Welcome to Krate
description: Start a web project with React or Krate signals, explore the compiler and migrate an existing app.
template: hero
hero:
  title: Build for the web
  tagline: Write React or Krate TSX. Ship static HTML, then add server rendering and interactivity where you need them.
  actions:
    - link: /docs/installation/
      text: Get started
    - link: /playground/
      text: Open Playground
      variant: secondary
tags:
  - homepage
  - overview
categories:
  - general
---

```sh
npx create-krate-app@latest my-app
```

## Highlights

- [Build your first page](/docs/first-page/) · Add a button and update its state.
- [Connect an API](/docs/features/api-routes/) · Serve data from TypeScript, Go or Rust.
- [Choose a rendering mode](/docs/core-concepts/rendering/) · Compare static, server and streaming routes.
- [Deploy your site](/docs/guides/deployment/) · Pick a host and prepare the build.

## A taste

```tsx
// src/pages/index.tsx
import { useState } from "react";

export default function Counter() {
  const [count, setCount] = useState(0);
  return <button onClick={() => setCount(n => n + 1)}>Count: {count}</button>;
}
```

Krate turns `useState` into a signal. The initial count is in the HTML.
A click updates the text inside the button. [Inspect the compiled output](/demos/compiled/).

## Moving an existing project

[React compatibility](/docs/guides/react-compatibility/) ·
[Next.js migration](/docs/guides/migrating-from-nextjs/) ·
[Vite migration](/docs/guides/migrating-from-vite/)

## Where to go next

The `@latest` command installs the stable channel. These docs cover **0.7 beta**.
Follow [Upgrading](/docs/guides/upgrading/#from-06-to-07) for the Rust prerelease.
Opon runs config, plugins and build functions. Node remains the default for server JavaScript.

- [0.7 beta.2 · Far less JavaScript per page](/docs/guides/releases/#less-javascript)
- [0.7 beta.1 · Layout checks, primitives and search](/docs/guides/releases/#first-beta)
- [0.7 alpha.8 · Experimental scriptc API routes](/docs/guides/releases/#scriptc)
- [0.7 alpha.7 · Opon for builds and server code](/docs/guides/releases/#opon)
- [CLI reference](/docs/cli/) · [Configuration](/docs/configuration/) · [Runtime API](/docs/reference/runtime-api/)
- [How these docs work](/docs/contributing/docs-site/) · [Architecture](/docs/contributing/architecture/)
