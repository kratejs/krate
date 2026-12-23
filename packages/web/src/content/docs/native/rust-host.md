---
title: Rust Host Code
order: 4
description: Call Rust functions, streams and signals from the UI of a Krate Native app - signatures, types, errors, shared state, crates and the native API.
---

# Rust Host Code

> **Labs.** Part of [Krate Native](/docs/native/), which is in [Labs](/docs/guides/labs/) and under construction.

A `.rs` file that the UI imports is always [host code](/docs/native/host-code/).
The UI imports its public functions and signals by name and calls them like
async functions:

```tsx
import { list, add, watch, COUNT } from "../lib/tasks.rs";

const tasks = await list();
const task = await add("write docs");
for await (const n of watch()) { /* one value at a time */ }
<p>Open: {COUNT()}</p>
```

```rust
// src/lib/tasks.rs
use krate::prelude::*;

pub static COUNT: Signal<u32> = Signal::new(0);

#[derive(Serialize, Deserialize)]
pub struct Task { pub id: u64, pub title: String }

pub async fn list() -> Vec<Task> { /* ... */ }

pub fn add(title: String) -> Result<Task> { /* ... */ }

pub fn watch() -> impl Stream<Item = u32> { COUNT.watch() }
```

It needs [Rust](https://rustup.rs) 1.88 or newer on the machine that builds the
app, and nothing on the machine that runs it. An app without `.rs` imports needs
no Rust. `krate native init my-app --rust` makes a small app with Rust host code.

## Functions

- The names in the UI are the names in Rust. Only `pub` functions can be imported.
- An `async fn` runs on tokio. A function that is not async runs on a thread of
  its own and may block, for example in a database driver.
- Parameters are owned values: `String` and not `&str`. An `Option` at the end
  may be left out in the UI.
- Generic and unsafe functions cannot be called ([`KR7261`](/docs/reference/diagnostics/)).

`krate::Ctx` as the first parameter tells who called. The UI does not see it:

```rust
pub async fn title(ctx: Ctx) -> Result<()> {
    sdk::window::set_title(ctx.window(), "Saved").await
}
```

When the caller does not wait any more (an aborted call, a closed window), the
future of an async function is dropped where it waits. A function that is not
async asks `ctx.is_cancelled()` from time to time.

## Errors

A function returns `Result<T>` with `krate::Error`, or any other error type:

```rust
pub fn open(path: String) -> Result<String> {
    if !path.ends_with(".md") {
        return Err(Error::new("bad_file", "only Markdown").with_data(json!({ "path": path })));
    }
    Ok(std::fs::read_to_string(path)?)
}
```

The promise is rejected with the `code`, the `message` and the `data`. `?` turns
another error into one with the code `internal` and its text. `Result<T, String>`
and `anyhow::Result<T>` work too.

A panic rejects the promise with the code `panic`, and the program goes on. The
UI sees its text while the app is developed only; the log always has it. Some
things end the program all the same: a stack overflow, `std::process::abort`, and
a panic while another one unwinds. Calls then fail with the code `unavailable`.

## Types

The editor gets TypeScript types from the source, with serde's attributes
(`rename`, `rename_all`, `skip`, `default`, `flatten`, `tag`, `untagged` and the
others).

| Rust | UI |
| --- | --- |
| `bool`, `String`, `char` | `boolean`, `string` |
| integers and floats | `number` (exact up to 2^53) |
| `Option<T>` | `T \| null` |
| `Vec<T>`, sets, arrays | `T[]` |
| `Vec<u8>`, `krate::Bytes` | `Uint8Array` |
| `[u8; N]` | `number[]` |
| `(A, B)` | `[A, B]` |
| `HashMap<K, V>`, `BTreeMap<K, V>` | `Record<string, V>` |
| `std::time::SystemTime`, `krate::Date` | `Date` |
| `chrono`, `jiff`, `uuid`, `url` types | `string`, as their serde feature writes them |
| a struct | an object |
| an enum | a union, in the form serde gives it |
| `()` | `void` |

A type that the page sends and gets in different forms has two declarations:
`Task` is what comes out, `TaskInput` what goes in, where fields with a default
may be left out.

What cannot be told from the source, such as a type of a crate that is not in the
table or a `Serialize` written by hand, is `unknown`, with the warning `KR7262`
at its place. The value itself is right; return a type of your own to have its
type too.

Large binary data is fastest as `krate::Bytes`, which is not copied value by
value.

The declarations are in `.krate/native/types`. `rootDirs` in `tsconfig.json`
connects them to the imports; the starter app has it:

```json
{ "compilerOptions": { "rootDirs": [".", ".krate/native/types"] } }
```

## Streams

A function that returns `impl Stream<Item = T>` is an `AsyncIterable<T>` in the UI.
Any stream does, such as one of `tokio-stream`. `stream` makes one of code:

```rust
pub fn ticks() -> impl Stream<Item = u32> {
    stream(|to| async move {
        for n in 0.. {
            to.send(n).await;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    })
}
```

The code runs while the UI reads. When it leaves the loop, the code is dropped
where it waits. An error ends the stream: use `Item = Result<T>`, and
`try_stream` for code with `?`. `Result<impl Stream<Item = T>>` can fail before
the first value.

## Signals

A `pub static` with a `Signal<T>` is a signal in the UI, tracked like a signal of
the page. It is `undefined` until the host has sent the first value.

```rust
COUNT.set(3);
COUNT.update(|n| *n += 1);
let now = COUNT.get();
```

A value that cannot be made at compile time goes into a `LazyLock`:

```rust
pub static NAMES: LazyLock<Signal<HashMap<u32, String>>> = LazyLock::new(Default::default);
```

## Modules, crates and shared state

Every `.rs` file below `src` is a module by its path: `src/lib/tasks.rs` is
`crate::lib::tasks`. Use other files with `use crate::lib::db;` or `use super::db;`,
and do not write `mod db;`. A folder with a `mod.rs` is an ordinary module. API routes
in `src/api` and folders with a `Cargo.toml` of their own are left out.

`serde`, `serde_json` and `tokio` are there. Other crates come from a `Cargo.toml` in
the root of the project, which also makes rust-analyzer and `cargo clippy` work.
`krate doctor --fix` writes one:

```toml
[package]
name = "host-code"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
path = ".krate/native/rusthost/src/krate-host.rs"

[dependencies]
krate = { path = ".krate/rust-api/krate", default-features = false, features = ["native"] }
serde = { version = "1", features = ["derive"] }
```

Krate writes the files below `.krate` when it builds, so build the app once first.
Its `[profile]`, `[patch]` and `[features]` and its `Cargo.lock` apply, but not
`panic = "abort"`.

A project that is built for the web too can have [API routes in Rust](/docs/features/rust-api-routes/)
beside it. The app does not have them: it has no server. One `Cargo.toml` serves
both: the library is the host code, and the routes are an `[[example]]`.

`init` in `src/_state.rs` opens what all functions share, once, before the first
call:

```rust
// src/_state.rs
pub struct State { pub db: Db }

pub async fn init() -> krate::Result<State> {
    let dir = krate::sdk::os::app_data_dir().await?;
    Ok(State { db: Db::open(dir.join("app.db"))? })
}
```

```rust
use crate::_state::State;

pub fn count() -> Result<u64> {
    krate::state::<State>().db.count()
}
```

An app whose `init` fails does not start; the error is in the log.

## The native API

Host code calls the [native API](/docs/native/sdk/) with `krate::sdk`. It needs no
permission.

```rust
use krate::prelude::*;

pub async fn choose() -> Result<Option<String>> {
    let files = sdk::dialog::open_file(sdk::dialog::Open {
        title: "Choose a picture".into(),
        ..Default::default()
    });
    Ok(files.await?.pop().map(|p| p.display().to_string()))
}
```

These areas have functions and types: `app`, `badge`, `clipboard`, `db`, `dialog`,
`kv`, `login`, `menu`, `notify`, `os`, `power`, `screen`, `shortcut`, `theme`, `tray` and
`window`. Every other operation is there by its id, with the same arguments and
values as in the UI:

```rust
let files: Value = sdk::call("krate/downloads.list", ()).await?;
let mut events = sdk::subscribe::<_, Value>("krate/downloads.events", ());
while let Some(event) = events.next().await { /* ... */ }
```

Files, network and processes need no API: use `std::fs`, `std::process` or a crate.

## Functions that run in the build

A comment marks a function whose value is put into the page when the app is
[built](/docs/native/build-functions/):

```rust
// krate:build
pub fn version() -> String { env!("CARGO_PKG_VERSION").into() }
```

It runs without `init` and without the native API.

## Developing

`krate native dev` compiles the host code again after an edit and restarts only its
program: the window and the state of the page stay, and signals send their values
again. An error of the compiler is in the terminal and the overlay with file and
line, and the last good program keeps running. Edits of path dependencies and of
files read with `include_str!` count too.

The first build compiles the crates and takes a minute or so. Cargo's output is in
`.krate/cache/rust-host`; `krate clean --cache` removes it. `--target` needs the target of
rustup and a linker for the other system (`KR7264`).

To debug, set `debug = true` in `[profile.dev]` and attach `lldb`, `gdb` or your editor to the
process `krate-rusthost`.

## What the build generates

| Path below `.krate` | Content |
| --- | --- |
| `native/rusthost` | The package of the program: your files as modules, and a table of what the UI imports |
| `native/types/<module>.rs.d.ts` | Types for the editor |
| `rust-api/krate` | The crate `krate`, as source |

The program is `rusthost/krate-rusthost` in the app directory, and inside of the
executable of a release. The shell starts it as a child process and talks to it
over a private socket.
