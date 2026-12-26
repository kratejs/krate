---
title: Contributing
order: 1
description: Build Krate from source, run the tests, and understand how the compiler works.
sidebar:
  label: Contributing
  order: 5
  collapsible: true
  defaultOpen: true
---

# Contributing

## Repository layout

The Rust workspace in `crates/` contains the compiler, CLI, server and desktop
shell. See [Architecture](/docs/contributing/architecture/). The npm wrapper is
in `packages/core`. Browser code lives in `packages/runtime` and the documentation
site in `packages/web`. The Go compiler in `packages/compiler` is deprecated.

## Development workflow

Use Rust 1.98 or later and the pnpm version listed in `package.json`.
From the repository root, build the packages before compiling the CLI.

```sh
pnpm install --frozen-lockfile
pnpm build
cargo build -p krate-cli
./target/debug/krate-rs build examples
```

## Testing

Run `cargo test --workspace` for Rust and `pnpm test:js` for JavaScript.
For a focused run, use `cargo test -p krate-serve --test it streaming::`.
Add integration tests as modules of the crate's `tests/it/main.rs`.
They share a process, so leave the environment and working directory unchanged.

## CI/CD

Rust CI runs compiler tests on Linux, macOS and Windows. CI checks the JS
packages, install process and documentation. Run `pnpm sync:docs` and
`pnpm check:docs` after editing the [docs](/docs/contributing/docs/).
