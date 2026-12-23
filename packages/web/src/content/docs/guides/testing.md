---
title: Testing
order: 13
description: Test Krate apps - build checks, types, and browserless component tests.
---

# Testing

Krate ships no test runner of its own. This guide shows how to test a Krate app
with the tools you already use.

## Compiler-enforced checks

The fastest feedback loop is the compiler itself:

```sh
krate build        # fails on compile errors
krate types        # regenerate route/content types
npx tsc --noEmit   # typecheck the app
krate check        # a11y/SEO/perf quality gates
```

Put these in CI so a bad page can't merge. See
[Quality Checks](/docs/features/quality-checks/) and
[Typed Routes](/docs/features/typed-routes/).

## Unit-testing logic

Component logic is plain TypeScript functions, so you can test it without a
DOM. Extract logic into modules and test with **Vitest**:

```sh
npm i -D vitest
```

`npx create-krate-app@latest add vitest` installs it with a config that knows the
`@/` alias, a `test` script and an example test.

```ts
// src/lib/cart.test.ts
import { describe, it, expect } from "vitest";
import { addItem } from "./cart";

describe("addItem", () => {
  it("appends", () => {
    expect(addItem([], { id: "a" })).toHaveLength(1);
  });
});
```

## Testing components

Krate components are functions that return JSX trees, not React elements. You
can call a component and inspect the tree the same way the compiler does, or
render it to a string on the client. For DOM behavior, use a DOM environment:

```sh
npm i -D vitest happy-dom
```

```ts
// vitest.config.ts
import { defineConfig } from "vitest/config";
export default defineConfig({ test: { environment: "happy-dom" } });
```

```ts
import { describe, it, expect } from "vitest";
import { createSignal, createEffect } from "@krate/runtime";

describe("signals", () => {
  it("tracks updates", () => {
    const [n, setN] = createSignal(0);
    const seen: number[] = [];
    createEffect(() => seen.push(n()));
    setN(1);
    expect(seen).toContain(1);
  });
});
```

## Components that use the router

`mockRouter` from `@krate/runtime/testing` gives `usePathname()`, `useParams()`,
`useSearchParams()`, `useSelectedLayoutSegment()` and `useRouter()` a route, and
records navigation instead of loading a page. It needs a DOM environment.

```ts
// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it } from "vitest";
import { useParams, useRouter } from "@krate/runtime";
import { mockRouter, type MockRouter } from "@krate/runtime/testing";

let router: MockRouter;
beforeEach(() => {
  router = mockRouter({ route: "/blog/[slug]", params: { slug: "hello" } });
});
afterEach(() => router.restore());

it("goes to the next post", () => {
  useRouter().push("/blog/next");
  expect(router.calls).toEqual([{ method: "push", href: "/blog/next" }]);
});
```

| Option or member | Meaning |
|---|---|
| `route`, `params` | The route pattern and the values of its dynamic segments; the URL is built from them |
| `url` | The URL to start at (`"/list?page=2"`). Pass `route` too when the code reads `useParams()` |
| `calls` | Every `push`, `replace`, `prefetch`, `back`, `forward` and `refresh`, and clicks on same-origin links, in order |
| `navigate(url, route?)` | Moves to a URL as a finished navigation would |
| `restore()` | Puts the real router and the previous URL back |

`push` and `replace` also move to the new URL, so the hooks see it.

## Linting

`@krate/eslint-plugin` finds mistakes that type checking misses, such as reading
a signal without calling it or changing its value in place:

```sh
npm install -D eslint @krate/eslint-plugin
```

```js
// eslint.config.js
import krate from "@krate/eslint-plugin";

export default [krate.configs.recommended];
```

ESLint reads only JavaScript files by itself. For TypeScript, add
[typescript-eslint](https://typescript-eslint.io) (`npm install -D typescript-eslint`):

```js
// eslint.config.js
import krate from "@krate/eslint-plugin";
import tseslint from "typescript-eslint";

export default [
  {
    files: ["**/*.{ts,tsx}"],
    languageOptions: { parser: tseslint.parser, parserOptions: { ecmaFeatures: { jsx: true } } },
  },
  krate.configs.recommended,
];
```

| Rule | Reports |
|---|---|
| `@krate/call-signals` | `count + 1` where `count` is a signal, memo or resource. `--fix` writes `count()` |
| `@krate/no-signal-mutation` | `items().push(x)`, which updates nothing on the page |
| `@krate/no-async-effect` | An `async` function in `createEffect` or `createMemo`, which stops tracking at the first `await` |
| `@krate/no-set-in-memo` | A signal set while a memo computes |

## End-to-end tests

`@krate/core/playwright` gives [Playwright](https://playwright.dev) a fixture that
builds the app, serves it on a free port and stops it afterwards:

```sh
npm install -D @playwright/test
npx playwright install chromium
```

```ts
// e2e/home.spec.ts
import { expect, test } from "@krate/core/playwright";

test("shows the title", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
});
```

Run it with `npx playwright test`. `baseURL` is set, so `page.goto("/")` opens the
app. It is built once per run, and each worker gets its own server. In
`--ui` mode each worker builds the app itself, so a run has your last change.

Set options in `playwright.config.ts`:

```ts
import { defineConfig } from "@playwright/test";
import type { KrateAppOptions } from "@krate/core/playwright";

export default defineConfig<object, { krateOptions: KrateAppOptions }>({
  testDir: "e2e",
  use: { krateOptions: { env: { DATABASE_URL: "file:test.db" } } },
});
```

| Option | Meaning |
|---|---|
| `dir` | The app's folder (default: where Playwright runs) |
| `build` | `false` serves the existing `dist` |
| `env` | Extra environment variables for the build and the server |

Projects that need a different `env` at build time need a `dir` of their own: two
builds of one folder replace each other.

The `krate` fixture has the server's `url`, and `output()` returns what it logged.

Without Playwright, build the site, serve the output and check the HTML with
`curl` or `fetch`:

```sh
krate build
krate serve   # serves dist + sidecars
```

Static pages are plain HTML, so most assertions are just string/DOM checks on
`dist/**/index.html`.

## Testing API routes and server actions

Route handlers and server actions are plain functions, so a unit test imports
the module and calls it; no server runs. `@krate/runtime/testing` has two small
helpers for the parts that are not plain: building the `Request` and the
`(request, { params })` call a route gets, and the request context a server
action reads with `cookies()` and `headers()`. It is Node-only; import it from
test files, never from app code.

```ts
// src/api/users/[id].test.ts
import { describe, expect, it } from "vitest";
import { callRoute } from "@krate/runtime/testing";
import * as route from "./[id]";

describe("GET /api/users/:id", () => {
  it("returns the user", async () => {
    const res = await callRoute(route, "GET", "/api/users/7?verbose=1", { params: { id: "7" } });
    expect(res.status).toBe(200);
    expect(await res.json()).toMatchObject({ id: "7" });
  });

  it("creates with a JSON body", async () => {
    const res = await callRoute(route, "POST", "/api/users", { json: { name: "ada" } });
    expect(res.status).toBe(201);
  });
});
```

`callRoute(module, method, pathOrUrl | Request, options)` calls the module's
named export for the method (`GET`, `POST`, ...), like the server does:
`HEAD` is answered from `GET` without a body, `OPTIONS` answers `Allow`, a
default export that takes `(request, context)` handles every method, and a
method with no handler returns `405` with `Allow`. Options are `params` (the
dynamic segments), `headers`, `json` and `body`. The handler is a plain
`(Request, { params }) => Response`, so you can also call it directly:
`await GET(new Request("http://localhost/api/x"), { params: {} })`. A
Next.js `NextRequest` test becomes a plain `Request`; `request.cookies` is a
runtime feature, so pass a `cookie` header (`headers: { cookie: "a=1" }`) and
read it as the route does.

A server action (an export of a `"use server"` file) is an ordinary async
function when you import it in a test. Only `cookies()`, `headers()` and
`getActionContext()` from `@krate/runtime/server` need a request, which
`runAction` provides:

```ts
import { expect, it } from "vitest";
import { runAction } from "@krate/runtime/testing";
import { login } from "./actions";

it("sets the session cookie", async () => {
  const { result, setCookies } = await runAction(() => login(formData), {
    cookies: { theme: "dark" },
    headers: { "user-agent": "vitest" },
  });
  expect(setCookies[0]).toMatchObject({ name: "session", deleted: false });
});
```

`runAction` resolves with the action's return value and every `cookies().set()`
and `delete()` call; an action that throws, including through `redirect()`,
rejects. It does not run the CSRF origin check, argument decoding or the HTTP
layer; cover those with an end-to-end test against `krate start`.

Routes that import native packages or Node built-ins run on the Node sidecar in
production; in a unit test they run in Vitest's Node, so what you import is
what runs. To test the built embedded-runtime artifact instead, load
`dist/.krate/api/<route>.js` (an IIFE exposing `__krate_route`); for the Node
artifact import `dist/.krate/api-node/<route>.js`.

## See also

- [Quality Checks](/docs/features/quality-checks/)
- [Error Handling](/docs/guides/error-handling/)
- [Deployment](/docs/guides/deployment/)
