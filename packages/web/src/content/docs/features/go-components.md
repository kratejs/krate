---
title: Go Components
description: Move Go components to TSX and keep Go logic in API routes.
order: 6
badge:
  text: Removed in 0.7
  variant: beta
---

# Go Components

Krate 0.7 removed Go components. Replace imports of `.server.go` and
`.runtime.go` files with TSX components and remove `go.componentDirs`.

## Quick start

Move markup to a [server component](/docs/features/server-components/).
For example, replace a Go badge with this component.

```tsx
// src/components/Badge.tsx
export function Badge({ label }: { label: string }) {
  return <span className="badge">{label}</span>;
}
```

Import `Badge` from the TSX file. If the component needs request data,
use a [runtime component](/docs/core-concepts/component-tiers/) or SSR.
Keep Go business logic behind a [Go API route](/docs/features/api-routes/#go-routes).
Desktop apps can still import [Go host functions](/docs/native/go-host/).
