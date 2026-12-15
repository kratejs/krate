# @krate/docs

The Krate framework docs as plain Markdown files, for coding agents that read
docs from disk instead of using the Krate MCP server. It is an optional
download: no scaffold and no other `@krate` package depends on it.

```sh
npm i -D @krate/docs
```

Install the same version as `@krate/core` (for example
`npm i -D @krate/docs@0.5.0`), so the docs match the compiler you run.

Files land in `node_modules/@krate/docs/`:

- `INDEX.md`: every page with its title and description. Start here.
- `llms.txt`: the same index in `llms.txt` form.
- `docs/`: the pages, laid out like https://krate.js.org/docs/
  (`docs/getting-started.md`, `docs/features/...`, `docs/reference/...`).

These are the same pages the `krate` binary embeds for its MCP `search_docs`
tool. The sources live in `packages/web/src/content/docs` in the
[Krate repository](https://github.com/kratejs/krate); the package is generated
from them at release time.

Licensed under Apache-2.0.
