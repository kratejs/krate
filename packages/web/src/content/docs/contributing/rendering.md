---
title: Rendering internals
order: 3
description: How static shells, dynamic regions, and the SSR/ISR sidecar fit together.
---

# Rendering internals

A static route can be served directly from its HTML file. For request-time
rendering, the build leaves fallback HTML between pairs of markers in the file.

```html
<!--krate:hole:page-->Loading<!--/krate:hole:page-->
```

`crates/krate-serve/src/shell.rs` splits the document at those markers.
`render.rs` fills each part using the configured renderer. Node is the default.
Set `ssr.ssrRuntime` to `"opon"` to run compatible code in the server process.

- **SSR** waits for the page body before committing the status. This lets a
  page redirect, return a 404 or report a render error.
- **Streaming** can send the static prefix immediately when there is no page
  hole. Ordinary regions follow in order. A deferred region inside Suspense
  keeps its fallback until its replacement arrives.
- **ISR** caches the assembled page and refreshes stale entries in the background.

See [Rendering](/docs/core-concepts/rendering/) for route examples.
