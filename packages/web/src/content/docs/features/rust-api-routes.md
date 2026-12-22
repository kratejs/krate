---
title: Rust API Routes
description: Write API endpoints in Rust with src/api/*.rs, compiled by your own cargo.
order: 6
badge:
  text: New
  variant: new
---

# Rust API Routes

A `.rs` file in `src/api/` is an API route, next to the
[TypeScript and Go routes](/docs/features/api-routes/) of the project. Krate
compiles all of them into one program with your own `cargo` and runs it beside
the server.

```rust
// src/api/hello.rs - GET /api/hello
use krate::prelude::*;

pub async fn GET() -> Json<serde_json::Value> {
    Json(json!({ "hello": "world" }))
}
```

Run `krate dev` and open `/api/hello`. The only thing you need is Rust 1.85 or
newer ([rustup.rs](https://rustup.rs)). Sites without `.rs` routes do not need
it, and neither does the machine that runs `krate start`: only the build does.

## Files and routes

| File | Route |
|------|-------|
| `src/api/hello.rs` | `/api/hello` |
| `src/api/users/index.rs` | `/api/users` |
| `src/api/users/[id].rs` | `/api/users/42` |
| `src/api/files/[...path].rs` | `/api/files/a/b.txt` |
| `src/api/docs/[[...rest]].rs` | `/api/docs` and everything below it |
| `src/api/_db.rs` | none: a [helper module](#helper-modules) |

A route file exports one function for each method it serves: `GET`, `HEAD`,
`POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`. `ANY` takes every method without a
function of its own. `HEAD` is answered from `GET`, `OPTIONS` with the list of
methods, and any other method with `405` and `Allow`.

The most specific route serves a URL, whatever its language: `users/me.ts`
comes before `users/[id].rs`. Two files that serve the same route are an error
that names both.

## Handlers

A handler takes the [request](#the-request), or nothing. It returns anything
that can be a response:

```rust
// src/api/users/[id].rs
use krate::prelude::*;

#[derive(Serialize, Deserialize)]
pub struct User {
    id: u64,
    name: String,
}

pub async fn GET(req: Request) -> Result<Json<User>> {
    let id: u64 = req.param("id")?;
    let user = find(id).await?.ok_or(Error::not_found("no such user"))?;
    Ok(Json(user))
}

pub async fn PUT(req: Request) -> Result<Response> {
    let user: User = req.json().await?;
    save(&user).await?;
    Ok(Response::json(&user).status(201).header("x-saved", "yes"))
}

pub async fn DELETE(req: Request) -> Result<()> {
    remove(req.param("id")?).await
}
```

| Return type | Response |
|-------------|----------|
| `Response` | what you built |
| `Json<T>` | JSON of any `Serialize` type |
| `&'static str`, `String` | text |
| `Vec<u8>` | bytes |
| `()` | 204 |
| `(u16, T)` | `T` with that status |
| `Option<T>` | `T`, or 404 |
| `Result<T, E>` | `T`, or the [error](#errors) |

The types a handler returns are `pub`, as the handler is.

An `async` handler must not block: use the async version of a library, or
`tokio::task::spawn_blocking`. A handler that is **not** `async` runs on a
thread of its own, so it may block, which suits `std::fs` or `rusqlite`:

```rust
pub fn GET() -> Result<String> {
    Ok(std::fs::read_to_string("data/motd.txt")?)
}
```

### The request

```rust
pub async fn POST(req: Request) -> Result<Json<Reply>> {
    let id: u64 = req.param("id")?;                      // [id], parsed
    let page: u32 = req.query("page")?.unwrap_or(1);     // ?page=2
    let filter: Filter = req.query_as()?;                // the whole query as a struct
    let agent = req.header("user-agent");                // Option<&str>
    let session = req.cookie("session");                 // Option<String>
    let input: Input = req.json().await?;                // the body
    // ...
}
```

A parameter, query, JSON body or form that does not fit its type is answered
with `400` and a message. `req.method()`, `req.url()`, `req.path()`,
`req.query_string()` and `req.headers()` have the rest.

Besides `json()`, the body can be read once with one of these:

- `form::<T>()`: the text fields of a form, urlencoded or multipart, as a
  struct.
- `form_data()`: all fields and uploaded files: `form.text("title")`,
  `form.file("photo")` with its `data`, `file_name` and `content_type`.
- `text()` and `bytes()`.
- `body()`: chunks as they arrive, for uploads that should not be held in
  memory:

```rust
let mut body = req.body()?;
while let Some(chunk) = body.chunk().await? {
    file.write_all(&chunk).await?;
}
```

### The response

```rust
Response::json(&value)
Response::text("hello")
Response::html("<p>hello</p>")
Response::bytes("image/png", png)
Response::redirect("/login").status(303)
Response::no_content()
```

Each takes `.status(201)`, `.header(name, value)`, `.append_header(name, value)`
and `.cookie(cookie)`:

```rust
Response::no_content().cookie(
    Cookie::new("session", token).http_only().secure().same_site("Lax").max_age(3600),
)
```

`Cookie::delete("session")` removes one.

### Streaming and server-sent events

`Response::stream` runs a closure that writes the body while it is sent. `send`
waits while the client is slow, and the closure is dropped when the client
leaves.

```rust
pub async fn GET() -> Response {
    Response::stream("text/csv", |out| async move {
        out.send("id,name\n").await?;
        for row in rows().await? {
            out.send(format!("{},{}\n", row.id, row.name)).await?;
        }
        Ok(())
    })
}
```

`Response::events` does the same for `EventSource`:

```rust
use std::time::Duration;

pub async fn GET() -> Response {
    Response::events(|events| async move {
        loop {
            events.send(Event::json(&stats().await?)?.name("stats")).await?;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
}
```

### Errors

`?` works on every error type. An error that is not one of Krate's becomes a
`500`: the server logs its text, and the client sees only
`{"error":"Internal Server Error"}` (in `krate dev` it sees the text too).

To tell the client more, return one of these. The body is `{"error":"..."}`.

```rust
Error::not_found("no such user")          // also bad_request, unauthorized, forbidden, conflict
Error::new(429, "slow down")
```

A handler may return another error type, such as `anyhow::Result<Json<User>>`.
In a function that returns `krate::Result`, turn an `anyhow::Error` into one with
`.map_err(Error::internal)?`. A panic is a logged `500` and does not stop the
server.

## Shared state

`src/api/_state.rs` makes what the handlers share, such as a database pool.
`init` runs once, before the first request:

```rust
// src/api/_state.rs
pub struct State {
    pub db: sqlx::PgPool,
}

pub async fn init() -> krate::Result<State> {
    let url = std::env::var("DATABASE_URL")?;
    Ok(State { db: sqlx::PgPool::connect(&url).await? })
}
```

```rust
// src/api/count.rs
use crate::_state::State;
use krate::prelude::*;

pub async fn GET() -> Result<Json<i64>> {
    let db = &krate::state::<State>().db;
    Ok(Json(sqlx::query_scalar("select count(*) from users").fetch_one(db).await?))
}
```

When `init` fails, `krate start` answers the routes with `503` and tries again
until it succeeds; `krate dev` shows the error. A `static` with
`std::sync::LazyLock` works too, for state that needs no `await`.

## Helper modules

A file or folder whose name starts with `_` is not a route. It is a module that
every route can use by its path from `src/api`:

| File | Module |
|------|--------|
| `src/api/_db.rs` | `crate::_db` |
| `src/api/_lib/mail.rs` | `crate::_lib::mail` |
| `src/api/users/_shared.rs` | `crate::users::_shared`, or `super::_shared` in `users/` |

A helper folder with a `mod.rs` is an ordinary Rust module that declares its own
files.

## Crates and your editor

`serde`, `serde_json` and `tokio` are always there. For other crates, and for
rust-analyzer, the project needs a `Cargo.toml`. Let Krate write it:

```sh
krate doctor --fix
krate build
```

```toml
# Cargo.toml
[package]
name = "api-routes"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
path = ".krate/rust-api/host/src/lib.rs"

[dependencies]
krate = { path = ".krate/rust-api/krate" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["fs", "io-util", "macros", "sync", "time"] }
```

Now `cargo add sqlx --features postgres,runtime-tokio` adds a crate to your
routes, and rust-analyzer, `cargo check` and `cargo clippy` see them. The `[lib]`
file and the `krate` crate are generated, so a fresh checkout needs one
`krate build` or `krate dev` first. Commit `Cargo.toml` and `Cargo.lock`; the
lock file pins the versions Krate builds with. Without one, Krate pins the
versions of its own dependencies.

Krate reads the dependencies, features, patches and profiles of this file,
including those a workspace shares (`uuid.workspace = true`). If the
`Cargo.toml` in the project's root is that of another program, put the one for
the routes in `src/api/`, with paths that start with `../../.krate`.

## Limits and settings

Everything in front of the other API routes is in front of these: middleware,
[CORS](/docs/reference/config/), security headers, `server.maxBodySize`
(`413`), `basePath` (a handler sees the path below it) and the values of your
`.env` files, in `std::env::var`.

A handler has 30 seconds to return its response (`KRATE_API_TIMEOUT_MS`), then
the client gets `504` and the handler is dropped at its next `.await`. Set
another limit for a file, in whole seconds up to an hour:

```rust
pub const MAX_DURATION: u64 = 5 * 60;
```

A streamed response is not cut once it has started. The handler is dropped in
the same way when the client leaves; start work that must finish anyway with
`krate::spawn(async { ... Ok(()) })`.

## Revalidating pages

```rust
krate::revalidate_path("/blog").await?;      // one page
krate::revalidate_layout("/blog").await?;    // every page below it
krate::revalidate_tag("posts").await?;       // what read the tag
```

They do what `revalidatePath` and `revalidateTag` do in
[JavaScript](/docs/guides/caching-and-revalidation/). Requests after the call
get a fresh page.

## Development and build

- `krate dev` starts at once and compiles the routes in the background. The
  first compile includes the crates and takes from ten seconds to a few
  minutes; later edits take a second or two. Requests wait for the first
  compile. After an edit, the last version that compiled serves until the new
  one runs. Each compile is a line in the terminal, with what came of it and
  how long it took, and so is a program that exits and is started again.
  Compiler errors are in the terminal and the overlay, with file and line.
- `krate build` compiles with optimizations. `krate start` and `krate serve` run
  the program and start it again if it exits.
- cargo's output is in `.krate/cache/rust-api`, a few hundred megabytes for a
  project with few crates. Krate empties it when it has grown to more than
  twice its first size, and `krate clean` removes it. (When the
  project's path has a `%`, which LLVM's linker cannot write to, it is in the
  user's cache folder instead.) In CI, cache this
  directory to build faster.
- `krate inspect` lists the routes with their methods, and `krate doctor` checks
  cargo.

| Variable | |
|----------|---|
| `KRATE_RUST_API_TARGET_DIR` | another directory for cargo's output, which several projects may share |
| `KRATE_RUST_API_TIMEOUT` | how long cargo may take (`30m` by default) |

`rust-toolchain.toml` and `.cargo/config.toml` in the project apply. A route can
be tested with `cargo test`: `Request::new("GET", "/api/users/1").with_param("id", "1")`
makes a request by hand.

## Deploying

`krate deploy --target docker` adds cargo and a C linker to the build stage of
the `Dockerfile`; the image that runs has only the finished program. The routes
cannot run on `vercel`, `netlify`, `cloudflare` or the portable `node` server,
and the deploy says so. The program is built for the machine that runs
`krate build`, so build on the platform you deploy to.
