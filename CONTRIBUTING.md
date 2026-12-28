# Contributing to Krate

Thanks for your interest in contributing to Krate! We welcome bug reports,
feature requests, documentation improvements, and pull requests.

## Getting Started

Krate is a monorepo built with pnpm workspaces plus a Rust compiler.

| Package | Location | Description |
|---------|----------|-------------|
| `@krate/core` | `packages/core` | npm wrapper + CLI entry point |
| `@krate/runtime` | `packages/runtime` | Client-side runtime (signals, hydration, router) |
| `@krate/components` | `packages/components` | Built-in component library |
| Compiler | `crates/` | Rust compiler (lexer, parser, bundler, renderer) |
| Docs site | `packages/web/` | Full docs site demonstrating the framework |

### Prerequisites

- [Rust](https://rustup.rs/) 1.98 or later
- [Node.js 20+](https://nodejs.org/)
- [pnpm](https://pnpm.io/)

### Setting up the repo

```sh
# Install JS dependencies (runtime, components, examples)
pnpm install --frozen-lockfile
pnpm build

# Build the compiler
cargo build -p krate-cli
```

### Running tests

```sh
cargo test --workspace
pnpm test:js
./target/debug/krate-rs build examples
```

### Continuous Integration

Two workflows run on every pull request: `CI` (`.github/workflows/ci.yml`) has
the docs, version and release checks, the JS tests and the install smoke tests,
and `Rust CI` (`.github/workflows/rust-ci.yml`) has the compiler's tests on
Linux, Windows and macOS. The Go compiler's tests no longer run in CI.

## Project Layout

```
crates/        Compiler, server, CLI and native shell
packages/
  native/      Go SDK for native host code
  runtime/     Client-side runtime - signals, hydration, SPA router, resources
  components/  Built-in UI components (shadcn/ui-style)
  core/       npm CLI wrapper that downloads/executes the platform binary
  core-*/      Per-platform binaries used by @krate/core (built in CI, not committed)
examples/      Docs + feature demo site (also used for integration tests)
```

## Development Workflow

1. Fork the repository and create a feature branch.
2. Make your changes. Keep them focused and small.
3. Add or update tests. New renderer/parser/bundler behavior should ship with
   Rust tests. Cover runtime changes with Vitest.
4. Format the files you changed with `rustfmt --edition 2024`, and run `cargo test --workspace`.
5. Run `pnpm build` from the repo root to verify the JS packages compile.
6. Open a pull request against the target branch.

## Pull Request Guidelines

- One logical change per PR. Keep the diff reviewable.
- Use a descriptive title and reference related issues.
- Update documentation (README, AGENTS.md) if user-facing behavior changes.
- Verify CI passes: Rust tests, JS package build, and the `examples/` build.

## Coding Conventions

- **Rust**: Follow standard `rustfmt` formatting. Prefer small, single-purpose
  functions (~10-50 lines). The renderer pipeline is intentionally split into
  typed IR nodes - keep it that way rather than merging slot types.
- **TypeScript**: Prefer signals and plain functions. No classes in the runtime.
- **No comments unless they explain *why***, not what.

## Report a Security Issue

Please do **not** open a public issue for security problems. See
[SECURITY.md](SECURITY.md) for how to report vulnerabilities privately.

## Getting Help

- Open an issue for bugs or feature requests.
- Use the discussion area for questions about usage.
