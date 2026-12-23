# Krate Native in Rust: inventory and design

This document covers the move of Krate Native (desktop apps in the system
webview) from Go (`packages/native`, `packages/compiler/internal/native`,
`packages/compiler/internal/build/native*.go`, `packages/compiler/cmd/krate/native*.go`)
to Rust. The Go shell keeps shipping until every row of the feature table is
`done`. Build and release scripts must not switch before that.

Status words in the tables:

- `done`: implemented, with tests that ran here (on Linux) and passed.
- `partial`: some of it works; the note says what is missing or not yet shown.
- `open`: not started.
- `dropped`: the Rust version does not have it, on purpose.

A row whose behaviour exists on macOS or Windows is not `done` until CI has run
it there. Such a row says `partial (mac/win: ...)`.

## 1. What stays as it is

| Contract | Defined by | Consequence |
| --- | --- | --- |
| Host call protocol | `packages/native/PROTOCOL.md`, `wire/testdata` | Same frames, endpoints, error codes, stream and signal rules. The golden vectors are shared by Go, TypeScript and Rust. |
| Page-side SDK | `packages/app` (TypeScript) | Not touched. Same ids, argument shapes and result shapes. |
| `app.json` | `shell/manifest.go` | Same fields, defaults and refusals. |
| App directory | `app.json`, `dist/`, `host/` | A directory built by the Go CLI runs in the Rust shell and the other way round. |
| Go host programs | `gohost` child protocol | Still separate processes started by the shell: socket in `KRATE_GOHOST_SOCKET`, `ready` line, exit on stdin EOF, SDK over `KRATE_GOHOST_PARENT`. |
| JavaScript host children and workers | `hostchild` | Same as above, plus `/__krate/hostchild/list`. |
| Dev control channel | `krate-shell --dev`, stdin and stdout | Same commands and replies, so the Go and the Rust `krate native dev` can both drive either shell. |
| Update feed, archives, signatures | `updater`, `krate-update-v1`, `krate-patch-v1` | An app updated by the Go tooling can move to a build made by the Rust tooling. |
| Crash report files | `crashreport` | Same JSON files and directory, because Go host children write there too. |

Go's end-to-end tests (`packages/compiler/internal/build/native_e2e_*_test.go`)
are the acceptance suite for the Rust shell: same example apps, same page
scripts, other binary. They compile the Go shell in one helper, `e2eBuildShell`,
which returns the binary named by `KRATE_E2E_SHELL` instead when that is set.
Tests that link Go host code into a shell of their own do not go
through it and need counterparts in Rust.

## 2. Crates

| Crate | Kind | Holds | Must not depend on |
| --- | --- | --- | --- |
| `krate-native-proto` | lib | Wire codec, protocol error type, `app.json` model and validation, permission table and sets, SDK id table, host transport addresses. No I/O beyond reading a frame. | tokio, any platform crate |
| `krate-native-platform` | lib | The `App` and `Window` traits, capability types, pure logic (layout, chrome, remote policy, accelerators) and one module per OS. The only crate with `unsafe`. | the SDK, the JS engine |
| `krate-native-update` | lib | Updates: feeds, signatures, rollouts, unpacking, patches, replacing the installed files, and bringing them back. | the platform crate, any window |
| `krate-native-embed` | lib | One-file apps: the archive in a copy of the shell, for ELF, PE and Mach-O, and reading it. | everything of Krate |
| `krate-shell` | lib and `krate-shell` binary | Scheme handler, registry, SDK areas, JS host, host children, workers, dev control, browser mode, updater client, crash reports. | oxc, the compiler crates |
| `krate-native` | lib used by `krate-cli` | The `krate native` commands: check, init, dev, build, test, profile, package, sign, notarize, keygen, rollout, patch, doctor. | the platform crate |

`krate-native-proto` is what the CLI and the shell share, so a manifest written
by one and read by the other is one Rust type. They share `krate-native-update` in the
same way: the CLI signs and publishes what the shell checks and installs. It is a
crate of its own because it needs archives and Ed25519, which the format crate does
not.

`krate-shell` uses `rquickjs` (the version `krate-jseval` pins) and shares its
polyfill sources, but not the crate itself: `krate-jseval` brings the oxc
parser and transformer for TypeScript, and the shell only runs a bundle that
the build has already compiled.

## 3. Threads and ownership

```
main thread        UI loop (GTK, AppKit, Win32). Owns every widget and webview.
tokio workers (2)  scheme requests, SDK functions, sockets, timers.
js-host thread     the QuickJS runtime. Owns the VM; nothing else touches it.
blocking pool      file system, SQLite, HTTP downloads, hashing.
```

- **UI thread.** Widgets live in a table owned by the main thread. The per-OS
  code implements one trait, `Desktop`, with plain synchronous methods that run
  there. Other threads hold an `AppHandle`, which is `Send + Sync` and carries
  closures to it: `post(FnOnce(&dyn Desktop))`, and `call`, which returns a
  future with the result. Nothing on the main thread waits for a worker.
- **Requests.** The platform layer turns a webview request into a
  `Request { method, path, query, headers, body, view }` and hands it to a
  `Handler`, whose future runs as a tokio task and returns a `Response`. The
  body of a response is either complete bytes or a channel of chunks.
- **Cancellation is dropping.** When a webview aborts a request, its body
  receiver is dropped. The producer's next send fails, the task ends, and
  everything it owned is dropped with it: calls, streams and subscriptions. The
  explicit `/__krate/cancel` endpoint aborts the same tasks. Go carries a
  context through every call for this.
- **Backpressure.** Streams use a channel of capacity one, so a producer waits
  until the webview took the previous frame, as in Go.
- **JS host.** Commands go to the JS thread over a channel, and results come
  back over oneshot channels. Timers and completed fetches are messages on the same
  channel, so the VM needs no lock.
- **Panics.** A host function that panics becomes an error frame with code
  `panic` (the task's `JoinError`). Callbacks from C catch panics at the
  boundary, because unwinding into GTK is undefined behaviour.

### The window layers

`Desktop` has two implementations. GTK has widgets that lay webviews out, so
the Linux layer drives those. AppKit and Win32 have none that fit, so both use
`toolkit::Core`, which holds everything but the native calls: the tables of windows
and views, layouts and dividers, releasing and restoring, menus' and views' state and
the order of events. It is generic over the trait `Native` and tested on every
system with a toolkit that writes down what it is told. So are the queue of
the main thread (`queue`), the navigation lock (`origin`), accelerators (`keys`),
clipboard formats (`winclip`, `macclip`), the frame and the look of windows (`chrome`,
`winlook`) and the streams of WebView2 (`stream`).

- **A dialog or an open menu runs an event loop inside a job of the queue.** The
  jobs behind it must run in that loop, so the queue takes one job at a time and
  wakes the loop again while more are waiting. On macOS the wake-up is a block of
  the run loop in its common modes and not of the main dispatch queue, which stands
  still while one of its blocks runs.
- **WebView2 is created asynchronously**, and its environment only after the
  loop has started. A view exists at once and gets its webview later; what is asked
  of it before is kept.
- **WebView2 reads a response to its end** before the page sees any of it.
  `/__krate/stream/`, `/__krate/signals` and `/__krate/hmr` therefore travel as web
  messages, through a `fetch` that a script puts into every page. The page tells
  how many chunks it has read, so a producer still waits for its reader. WebView2
  does not tell when a page aborts any other request.
- **WebKit raises an exception when a stopped task hears another word.** Tasks
  are in a table of the main thread under a number that is never used again, and
  each word looks its task up.
- **Keys of a menu bar on Windows** go to the browser process while a webview has
  the keyboard. WebView2 hands them back, and the app matches them itself.
- A window that is closed from inside a callback lives until the queue
  runs next.

### Other backends than the webview

A renderer that needs no webview plugs in as plain Rust.
`krate_native_platform::backend` is everything it needs, and
`krate-shell/tests/it/backend.rs` is a small one from outside the crate that runs a
whole session of the shell.

- A `Backend` has the name that `renderer` in `app.json` gives it, says what it needs of
  the machine, and starts an `EventLoop`. The program that is the shell calls
  `krate_shell::cli::main(args, &[&Renderer])`; the shell of a release calls it with none.
- It implements `Native`, the trait behind the layers of macOS and Windows, and gets
  windows and views by number, layouts and dividers, releasing and restoring, menus, dialogs
  and the order of events from `Core`. `Queue` is the queue of its main thread and `MainOnly`
  carries values through other threads.
- What only the engine of a browser has is "unsupported" by default: pages of the web,
  cookies and site data, PDF and printing, the DevTools protocol, extensions, downloads of
  the engine. The areas of the SDK turn that into their usual error.
- `Options.renderer` has the kind of window, the compiled logic of the pages and the
  directory of the app.
- Requests go to `Options.handler` with the view that asked, as those of a webview do. There is
  no socket, no C ABI and no copy of a body in between.
- `Desktop::query` evaluates an expression of a test in a page. A webview refuses it, and the
  shell then sends the page a script that brings the value back.
- An app that names a renderer the shell does not have ends with an error. It never opens in
  the webview instead, because its pages may be built for the other one. `KRATE_NATIVE_RENDERER` and
  `KRATE_NATIVE_WINDOW` choose for one run.

### The native renderer

The backend named `native` is in these crates. The webview shell links none of them.

| Crate | What it has |
| --- | --- |
| `krate-doc` | a document: styles, layout, input, find, drawing into tiles (Stylo and Blitz) |
| `krate-script` | QuickJS with a DOM over it, for the scripts of pages |
| `krate-native-renderer` | the `Backend`: `Native` over pages, input, menus, dialogs, pictures |
| `krate-soft` | the window named `cpu`: `winit`, `softbuffer` and what X11 adds on Linux, AppKit on macOS, Win32 on Windows |
| `krate-native-shell` | the program `krate-shell-native`: the shell with the backend linked in |
| `vendor` | forks of crates of the engine, of `winit` and of AccessKit's AT-SPI mapping, see `crates/vendor/PATCHES.md` |

- **The seam is `krate_native_renderer::window`.** A `WindowSystem` opens windows,
  draws a `Scene` of documents, shows menus and dialogs as pictures and tells of input.
  It knows no document and no script, and nothing behind it knows a window library. A
  GPUI window and those of macOS and Windows are further ones. `tests/it/paper.rs` of the
  crate is one without a display.
- **A page may be busy.** One of its scripts shows an `alert`, or its document waits for a
  style sheet, and the app has to go on because the answer may need the main thread. What
  is asked of the page meanwhile waits in its `View` and runs in order.
- **Requests** go to `Options.handler` as they are. A stream waits for its page after eight
  chunks. The document of a page is loaded beside the main thread, its parts are waited for.
- **Without the feature `script`** no engine is linked, and pages load, are drawn and take
  input. `Options.renderer.logic` is where the compiled logic of such pages will arrive; an
  app that has some is refused without the engine, and with it runs its scripts. Their
  `query` has to answer what the test driver asks and `ask` answers
  with an empty string already.
- **Accessibility.** `krate_doc::ax` makes a tree of a document by ARIA, HTML-AAM and accname
  and knows no system. `access.rs` of the renderer puts the trees of the documents of a
  window into one of AccessKit: each document is a subtree with ids of its own, and its place
  and zoom are the transform of the node that holds it. There is no tree before the
  window tells of a listener (`WindowEvent::Access`). Then the engine writes down which nodes
  change, and `Tree::update` looks at those, what is around them and what they name.
  Scrolling changes one node. Requests go through `Doc::act`, the way of real input.
  On Linux this makes the shell 1.5 MB larger (27.7 instead of 26.2), half of it AccessKit's
  adapter and what it adds to `zbus`.
- **Input methods.** The window says `Ime::Preedit` or `Ime::Commit`, `ime.rs` tells the page in the
  order of Chromium, and `OsWindow::text_input` says where the caret is, or that there is
  none, as in a password.
- **Two connections to X11.** `winit` has the windows. The other one, with a thread, has
  what `winit` cannot do and the surfaces, which have to work while its loop is held up.
- **Start.** The platform layer of `krate-script` is bytecode that its build script makes, and
  the larger scripts of an app are compiled by `krate native build` into `app/scripts`, each named by
  the hash of its address and source (`krate_native_proto::scripts`). The engine loads one only when
  its version is that of the file. Fonts of the system and the style sheets of the engine are made once,
  on another thread while the window opens (`krate_doc::prepare`). Deferred scripts wait for the
  first picture of their document, for at most 100 ms (`View::fresh`).
- **What a change costs.** A resolve only looks at nodes that are marked, and tests count
  its work (`krate-doc/tests/it/work.rs`, `incremental.rs`): colours lay out nothing, a width
  shapes no text, a row of a long list costs a row. Threads help from about 50 elements to
  style and 32 texts to shape. `KRATE_DOC_VERIFY_RESOLVE=1` does the whole work after
  each resolve and ends the program if it finds another result.
- **Type checks.** All of it but the modules of the other systems in `krate-soft` checks for macOS and Windows.
  With the script engine that needs a C compiler for the target.

#### The windows on macOS

Written and type-checked for both processors, and never run so far: no Mac is at hand, and
CI (`rust-native-renderer` in `rust-ci.yml`) has to run it first.

- **AppKit directly, without `winit`.** The platform crate has the hard parts for the
  webview already: frames with their looks and traffic lights, full screen, sheets, tabs,
  menus, dialogs, the clipboard, the dock, the tray, shortcuts, sleep and the theme. They
  are `krate_native_platform::backend::mac` now, a `Desk` that tells a `Host` what happens,
  and the webview layer is one of two hosts. With `winit` there would be a second
  application delegate and a second set of windows beside them. It also keeps to itself
  what this renderer needs: phases of a scroll, momentum, the commands of the key bindings,
  key equivalents before the menus, and a picture during a resize. The view with all of
  its input is one file.
- **Surfaces of the window server, without `softbuffer`.** On a Mac `softbuffer` has no
  buffer that stays. Each frame is a new one of the size of the window, zeroed, drawn
  whole and wrapped in a `CGImage`, whatever changed. Here a window has up to three
  `IOSurface`s (one while nobody sees it) as the contents of a `CALayer` in turn. The window server reads them where
  they are, only the damage is drawn, and what a surface missed since it was the newest is
  copied from that one (`apple/ring.rs`, tested against drawing all of it).
- **No Metal.** The pixels come from the processor. A texture would add a copy, a device
  that takes time and memory to start, and a queue, for a picture the window server
  composes either way. When a renderer draws on the GPU, a `CAMetalLayer` takes the place
  of `mac/picture.rs`.
- **Colors.** The surfaces are tagged as sRGB, which is what pages mean, and the window
  server converts them for the display.
- **In step with the display.** `CADisplayLink` of the view since macOS 14, which follows
  the window from display to display, and `CVDisplayLink` before. It rests while nothing has
  to be drawn. A window nobody sees is drawn four times a second at most,
  because its page may wait for a frame.
- **Resizing does not flicker** because `setFrameSize:` lays the page out and shows the new
  picture before it returns, in the transaction in which AppKit changes the frame. The price
  is that a page that takes long to lay out makes the edge lag behind the pointer. A
  picture of another size would stay at the corner and not be stretched.
- **Turns.** `App::turn` runs in a block of the main run loop, in the common modes, so that
  the app goes on while a menu, a dialog or a resize runs a loop of its own. A timer comes
  at the time a turn gives.
- **Menus, lists of selects and messages are those of the system**: `SystemMenus` and
  `SystemDialogs` of the seam. The renderer draws none, and `surface` gives none.
- **Keys.** A key with Command goes to the page before the menus, as in WebKit, which may
  keep it. When no menu wants it either, it comes again for its default. In a text field
  `NSTextInputContext` has every key first: it composes, or names the commands of the key
  bindings of the user (`moveWordLeft:`), which the document runs in place of what the key
  does elsewhere. A field for a password is not told to it. There the bindings every Mac
  has are in `apple/keys.rs`.
- **Held keys repeat.** The list of accents that AppKit shows instead asks for the text
  around the caret, which the view is not told.
- **Accessibility.** The view answers AppKit through the adapter of AccessKit. The first
  question makes the renderer send its tree.
- **Fonts** are looked up by `fontique` through CoreText, with a fallback for each script
  and Apple Color Emoji. It finds the hidden font of the system, which `system-ui`,
  `-apple-system` and `BlinkMacSystemFont` name. `ui-serif`, `ui-monospace` and `ui-rounded`
  are set in `krate-doc/src/fonts.rs`.
- **Closing.** A window that is dropped is closed when the loop runs next: AppKit tells other
  windows of the focus at once, and the renderer still has its tables open.
- **A shell for Macs** is in the platform packages for macOS (`krate-shell-native`). The
  bundle, the universal program, the signature and the hardened runtime are those of the
  webview shell. It needs no entitlement for compiled code: QuickJS interprets.

#### The windows on Windows

Written and type-checked for x86_64 and ARM64, and never run so far: no Windows machine is at
hand, and CI (`rust-native-renderer` in `rust-ci.yml`) has to run it first.

- **Win32 without `winit`.** The layer of the webview has the window already, with
  its frame, title bars, taskbar, full screen, dialogs, clipboard, tray and shortcuts. What
  of it knows no webview is `Desk` (`krate-native-platform/src/win/desk.rs`, public as
  `backend::win32`), and both kinds of app use it, so both look and behave the same. `winit`
  would bring a second window of its own, whose procedure would have to be replaced for the
  title bars, whose keys come without the characters of dead keys and AltGr in one event,
  and whose loop stops the app while the user holds the title bar. What was left to write
  is the loop, the input and the pixels (`krate-soft/src/win32`).
- **GDI and no swap chain.** The pictures come from the CPU. A flip-model swap chain
  with DirectComposition would copy them into an upload buffer, from there into one of two
  or three buffers of the window, and each of these needs what changed since it was
  shown last. It takes a D3D device, with its memory and its time at the start, and on a
  machine without a GPU that draws with the CPU as well. `BitBlt` from a DIB section copies
  the changed parts once into the surface the compositor has of the window. None of this was
  measured on Windows yet. `softbuffer` uses GDI too, but makes a new bitmap for every size,
  forgets the pixels with it and shows each rectangle by itself. Here the memory is
  a section that outlives the size, and all parts of a picture are copied by one call with a
  region. If pictures ever come from a GPU this choice has to be made again.
- **In step with the display.** A thread waits in `DwmFlush` while a window wants
  its next picture, and only then. A window that changes its size is drawn before Windows
  goes on, and what is new of it has the color of its edge until then, so that no
  white shows.
- **Who may call the renderer.** Windows calls back in the middle of calls. The window
  procedures write down what happened, and `Hub::go` tells the renderer when nothing of it is
  running: after the messages that waited, or from inside a loop of the system (moving,
  sizing, the menus of the window and of the tray), where a timer calls it. File and
  message dialogs run on a thread of their own, so their loops stop nothing.
- **Menus are drawn by the renderer, dialogs are those of the system.** Win32 menus
  have no public way to be dark, do not follow the scale of a second display in a window
  bar, and their loop holds the main thread. The tray keeps its Win32 menu. `alert`, `confirm` and
  `prompt` of a page are drawn, because the page waits for them on the main thread.
- **Input methods** go through IMM (`ime.rs`). Those made for TSF work through it by a layer of
  the system. TSF itself wants to read the text around the caret, which the window is not told.
- **Accessibility** is UI Automation through the adapter of AccessKit (`access.rs`). The first
  question makes the renderer send its tree.
- **Fonts.** `fontique` asks DirectWrite, with a fallback for each script and Segoe UI Emoji.
  `system-ui` is the font of messages, which depends on the language of Windows. Symbols count as
  letters of the script around them, so the fonts that have them are named for Latin, Greek
  and Cyrillic (`krate-doc/src/fonts.rs`).
- **Smoothing** is in shades of gray, as the webview draws the pages of these apps. Coverage goes
  through Skia's table for the colour of the text, with Chromium's gamma and contrast of Windows
  or those of the ClearType tuner (`krate-doc/src/glyphs.rs`); Linux blends it as it is, as
  Chromium does there. Subpixel text is drawn into opaque tiles when asked for with
  `KRATE_TEXT=lcd=rgb`, and is off: `KRATE_TEXT=off` hands glyphs back to the rasterizer.
- **The clipboard.** The bitmap of a copied image is promised and made when somebody pastes it.
  An image that another program copied as a bitmap reads as a PNG too.
- **Packages** are those of the webview shell without its WebView2 runtime. The shell is
  in the platform packages for Windows.

Open: the checks KR7320 to KR7264, the dependencies of packages, a release of the shell for Linux in
the npm packages, and what `native/renderer.md` lists as not built.

## 4. Values on the wire

Go reads and writes frames through a streaming encoder with hand-written code
for every type. In Rust:

- `Payload { json, blobs }` is one encoded value. The call endpoint splits a
  batch with `serde_json::value::RawValue`, so arguments and results that are
  only forwarded (to a Go host, a worker, or back) are never decoded.
- `serde` derives do the typed work: `Payload::encode(&T)` and
  `Payload::decode::<T>()`. Binary data is `bytes::Bytes` through a `Blob`
  newtype and is not copied; dates are a `Date` newtype.
- `Value` is the dynamic form (used by the JS host and by tests), with `Map`,
  `Set`, dates and blobs.

## 5. Bindings

| OS | How | Loaded at run time | Linked |
| --- | --- | --- | --- |
| Linux | Own FFI tables over `libloading` (`dlopen`) for glib, gobject, gio, libsoup 3, GTK 3, WebKitGTK 4.1, X11. D-Bus through `zbus` (pure Rust). | All of the above. A missing library gives an error that names the package to install, and `--doctor` still runs. | libc only |
| macOS | `objc2`, `objc2-foundation`, `objc2-app-kit`, `objc2-web-kit`, `block2`, `security-framework` (keychain) | Optional classes and selectors are looked up at run time | AppKit, WebKit and other frameworks that every Mac has |
| Windows | `windows`, `webview2-com` | The WebView2 runtime itself (installed on the machine) | Import libraries that ship inside the crates; the WebView2 loader is static |

Why WebKitGTK 4.1 with GTK 3 and not GTK 4 with WebKitGTK 6: it is what the Go
shell runs on, the XEmbed tray and the `GtkPaned` split views need it, and
distributions that ship 6.0 ship 4.1 too. The plan named GTK 4; staying on GTK 3 keeps
behaviour equal while the language changes. The FFI table is one struct per
ABI, so a GTK 4 table can come later.

Why not the `gtk` and `webkit2gtk` crates: they need pkg-config and the
development packages at build time, and a binary linked to WebKitGTK cannot
start far enough to say that WebKitGTK is missing.

**Build-time libraries.** Linux and Windows builds need no system libraries. The
macOS build needs Apple's SDK for the framework stubs, which the Go shell did
not need, because it looked frameworks up at run time. The cost is that a macOS shell
cannot be linked on Linux without an SDK. It is accepted because `objc2` gives
typed, reference-counted Objective-C where Go sends untyped messages, type
checking still works from any OS (`cargo check --target`; the shell needs stand-ins for
the C compilers of `ring`, SQLite and QuickJS, which may write empty files), and the release
already builds the macOS packages of `krate` on macOS runners.

**Cross-building an app** gets simpler for users. `krate native build --target`
no longer compiles a shell: it takes the prebuilt one from the
`@krate/core-<platform>` package of the target. Only Go host code is compiled,
by Go, which cross-compiles.

C code (QuickJS, SQLite) needs a C compiler for the target, as `krate` itself
already does.

## 6. Go host code and single-file releases

Go links host code into the shell process of a release. A Rust
shell cannot, so:

- **Go host code** always runs as a host child, in dev and in release. The
  generated child is the one dev builds use today. A Go panic no longer takes the
  windows down with it.
- **Go plugins are dropped**, as in the rest of the Rust version (decision of
  2026-12-22). A native plugin of the Go version is always a Go package:
  `krate-plugin.json` requires its `go` field, and `ts` only names helper code
  for the page. So no plugin written in TypeScript or JavaScript exists for
  native apps, and there is none to port. An app that lists `native.plugins` gets
  an error that says to move the code into its own Go or TypeScript host code. The
  build-time plugins of the compiler, which are JavaScript, are not affected.
- **One file per target.** `krate native build --release` puts the zipped app into a
  copy of the prebuilt shell (`krate-native-embed`). The shell has 32 bytes in its
  data, a mark and two numbers, which tell where the archive is; a start reads
  these and no file headers. On Linux and Windows the archive is behind the image.
  On macOS, where data there breaks code signing, it is the end of the table of
  symbol names, whose segment grows with it; the ad hoc signature that Apple
  silicon needs is made here, so every system builds for a Mac. Windows programs
  get their icon, version and manifest in a section of their own.
  Compiled Node, Bun and Deno hosts, workers and extensions stay beside the file.
- **The Go host in a release** is in the archive and written to the app's cache
  directory when it first starts, named by its hash and checked before each start.
  A package has a directory, so there it is a program beside the app: nothing is
  written, and the signature of the app covers it.
- **Shells with less.** The features `typescript` (QuickJS) and `sqlite` of
  `krate-shell` make four shells: `krate-shell`, `krate-shell-ts`,
  `krate-shell-db` and `krate-shell-lean`. A release takes the smallest that has
  what the app needs, and the first when the others are not there. They are built
  with `--profile shell`, which is made for size. The platform packages have to
  ship all four (open, with the switch to the Rust shell).
- **Shells for other systems** come from the npm registry, checked against the
  hash that it names (`release/download.rs`).

## 7. Dependencies of the shell

`tokio`, `hyper` (sockets and browser mode), `serde`, `serde_json`, `bytes`,
`rquickjs`, `rusqlite` (bundled SQLite), `ureq` with `rustls` (updates, host
`fetch`), `ring` (Ed25519, SHA-2), `zip` and `tar` (updates), `sha2` (names of partitions
on macOS and Windows), `zbus` (Linux), `libloading` (Linux),
`objc2*` (macOS), `windows` and `webview2-com` (Windows).

Not carried over from Go: `esbuild` (only the compiler used it), `purego` and
the hand-written D-Bus client and COM tables.

## 8. Security rules carried over

From `packages/native/SECURITY_REVIEW.md`. Each has a test that is ported before
the code of its stage.

| Rule | Where in Rust | Go test | Status |
| --- | --- | --- | --- |
| A request is identified by its webview, never by its header | `krate-shell::scheme`, `shell::identify` | `scheme/identity_test.go`, `shell/identify_test.go` | done (a scoped window that calls more than its scope is refused in a real window, `krate-shell/tests/it/binary.rs`) |
| A stream opens only from the view that started it | `scheme::stream` | `TestStreamCannotBeOpenedByAnotherView` | done |
| Signal gates see the native identity | `scheme::signals` | `TestSignalGateSeesTheNativeIdentity` | done |
| Window and view ids are claimed in one step | `krate-shell::windows` | `TestViewCannotSquatTheNextWindowID`, `TestConcurrentViewIDsKeepTheirScope` | done (an id is an owned `Claim`; dropping it frees the id and its scope) |
| A child window's scope is a subset of its opener's | `proto::permission` | `TestWindowOpenScopes`, `TestViewScopes` | done |
| Worker environments cannot inject code | `proto::worker` | `TestStartRefusesLoaderAndShellEnv` | done |
| A distributed app refuses `--dev` and other app directories | `krate-shell::cli` | `TestDistributedShellRefusesDevAndForeignApps` | done |
| Single-instance socket is not in shared `/tmp` | `sdk::instance` | `TestLongPathAvoidsTheSharedTempDir` | done |
| Static paths cannot leave the assets | `scheme::assets` | `TestStaticRejectsTraversal` | done |
| `fs` paths are resolved before the root check | `sdk::fs` | `TestTraversalIsDenied`, `TestSymlinkEscapeIsDenied`, `TestJunctionEscapeIsDenied` | partial (the junction case runs on Windows only) |
| Browser mode: token, host check, same-origin check | `krate-shell::browser` | `TestGuardRejectsCrossOriginCookieRequests` | done |
| Loopback transport needs its token, compared in constant time | `proto::transport` | `TestTCPHandshake`, `TestGuardEmptyTokenRejects` | partial (the rule and its test; the server is open) |
| App views navigate only on the app origin | platform layers | `TestAllowedNavigation`, `TestGUINavigationLock` | partial (mac/win: CI; Linux done) |
| Remote views cannot reach the app | `platform::remote`, `sdk::remote`, `Shell::handle` | `TestRemoteDecide`, `TestRemoteViewsHaveNoScope`, `TestGUIRemoteCannotReachApp` | partial (mac/win: CI; Linux done: `krate-native-platform/tests/it/remote.rs` tries it from the page, `krate-shell/tests/it/binary.rs` from the app) |
| Update files: signature binds app, target, version, hash | `krate-native-update::sign`, `download` | `TestSignatureGoodBadWrongKey`, `TestRelabeledOlderArtifactRefused` | done (checked after the download and once more before the install; `tests/it/updates.rs`) |
| Archives and patches cannot write outside the target | `krate-native-update::{archive,patch}` | `TestExtractRejectsEscapes`, `TestPatchRejectsHostilePaths` | done (`tests/it/extract.rs`, `tests/it/from_go.rs`; names with a drive are refused on Windows only) |
| The record of an update names no other files | `krate-native-update::boot` | none | done (`tests/it/first_start.rs`; pages may write where the record is) |
| Media requests without the permission are denied first | `sdk::media` | `TestScopeWithoutPermissionDenies` | done |
| `openExternal` takes only http, https and mailto | `sdk::os` | `TestCheckURL` | done |
| Product names cannot inject into package files | `krate-native::pkg` | `TestProductNameCannotInjectOrEscape` | open |

## 9. Feature table

### Shell core

| Feature | Go source | Go tests | Status |
| --- | --- | --- | --- |
| Wire codec, frames, golden vectors | `wire` | `wire/*_test.go` | done (`krate-native-proto/tests/it/golden.rs`) |
| `app.json` parsing and validation | `shell/manifest.go` | `shell_test`, `permissions_test`, `icon_test` | done (`krate-native-proto/tests/it/manifest.rs`) |
| Static files, SPA fallbacks, 404, CSP | `scheme/static.go`, `shell/match.go` | `scheme/static_test.go` | done (`krate-shell/tests/it/scheme.rs`) |
| Calls: batches, errors, cancel, panics | `scheme/call.go` | `scheme/call_test.go` | done (`krate-shell/tests/it/scheme.rs`) |
| Streams | `scheme/stream.go` | `scheme/stream_test.go` | done (`krate-shell/tests/it/scheme.rs`) |
| Signals with burst flush | `scheme/signals.go` | `scheme/signals_test.go` | done (`krate-shell/tests/it/scheme.rs`) |
| Window id, drag region and dev script injection | `shell/windowid.go`, `internal/chrome` | GUI tests | done (`krate-shell/src/inject.rs`, `krate-shell/src/chrome.rs`) |
| Embedded (single-file) app | `shell/embedded.go` | `embedded_test` | open |
| Browser mode (`--browser`) | `shell/browser.go` | `browser_test`, `NativeE2EBrowser` | done (`krate-shell/tests/it/binary.rs`; Go's end-to-end test in Chromium) |
| Dev control channel | `shell/dev.go`, `query.go` | `cmd/krate-shell/main_test.go` | done (`krate-shell/src/memory.rs`; the processes of WebView2 and WKWebView are only type-checked) |
| Dev tools: HMR hub, event log, client errors, memory | `shell/devtools.go` | `NativeDevSession` | partial (the memory page has no test of its own) |
| Inspector shortcut and endpoint | `shell/inspector.go` | `gui_errors_test` | open |
| `--doctor` probe | `shell/doctor.go`, `platform/probe` | doctor tests | partial (written, not tested) |
| Memory profiles, idle trim, memory report | `internal/memory`, `memstat` | `NativeBudgetGUI`, `gui_mem_test` | partial (WebKit settings of the profiles) |
| Crash reports | `crashreport`, `shell/crash.go` | `crashreport_test` | partial (`krate-shell/src/reports.rs`; fatal signals are tested with a real shell on Linux; the exception filter of Windows is only type-checked) |
| CPU profile of a run (`KRATE_CPUPROFILE`) | `gohost.StartCPUProfileAt` | `NativeReleaseE2E*` | done for the Go host, which writes its own; the shell takes none |

### Host code

| Feature | Go source | Go tests | Status |
| --- | --- | --- | --- |
| TypeScript host on QuickJS: functions, streams, signals | `hostjs` | `hostjs/*_test.go` | done (`krate-shell/tests/it/jshost.rs`) |
| Host `fetch`, crypto, timers, Web APIs | `jsruntime` | `jsruntime/webapi_test.go` | partial (works in `krate-shell/tests/it/jshost.rs`; Go's Web API matrix is not ported) |
| Host calls the SDK (`__krateHost.call`) | `hostjs/bridge.go` | `bridge_test` | done (`krate-shell/tests/it/jshost.rs`) |
| Host reload and source-mapped errors | `hostjs/host.go`, `sourcemap.go` | `host_test` | partial (reload and positions in the bundle are done; a whole error through a source map has no test yet) |
| Go host child: start, restart, signals reconnect | `gohost`, `scheme/remote.go` | `gohost_test` | done (`krate-shell/tests/it/child.rs`, with a real Go program when `KRATE_TEST_GOHOST` names one) |
| Go host under Delve (`--debug-go`) | `shell/godebug.go` | `NativeDebugGoHostRestart` | open |
| Node, Bun, Deno and compiled host children | `shell/hostchildren.go`, `hostchild` | `HostChildNode` | partial (Node and Bun in `krate-shell/tests/it/child.rs`; Deno and compiled ones have not run) |
| SDK over the private socket for children | `sdk/internal/bridge` | `RemoteTCPSendsToken` | partial (Unix socket in `krate-shell/tests/it/child.rs`; the TCP form of Windows has not run) |
| Native plugins (Go packages) | `plugin` | `plugin_test`, `NativePluginGUI` | dropped (section 6) |

### SDK areas (220 ids in `packages/native/sdk/ids.json`)

`partial (CI)`: the same code and tests as on Linux, which have not run on that
system yet.

| Area | Ids | Go source | Go tests | Linux | macOS | Windows |
| --- | --- | --- | --- | --- | --- | --- |
| permission | 1 | `sdk/permission` | `permission_test` | done | partial (CI) | partial (CI) |
| window (with views, layout, drops) | 30 | `sdk/window`, `platform/caps/layout.go` | `views_test`, `layout_test`, GUI | partial (dropping files with the pointer has not been tried) | partial (CI) | partial (CI) |
| chrome (title bars, tabs, sheets, jump list, share) | 23 | `sdk/chrome`, `platform/caps/chrome.go` | `chrome_test`, `NativeE2EChromeGUI` | done | partial (CI; the share menu needs a hand) | partial (CI) |
| dialog | 4 | `sdk/dialog` | GUI | done | partial (CI) | partial (CI) |
| menu (app menu, popup, context menus) | 5 | `sdk/menu` | `GUIMenus`, `GUIContextMenuCustom` | done | partial (CI) | partial (CI) |
| clipboard | 13 | `sdk/clipboard` | `clipmixed_test`, `GUIClipboard*` | done | partial (CI) | partial (CI) |
| fs | 10 | `sdk/fs` | `fs_test` | done | partial (CI) | partial (CI) |
| kv | 4 | `sdk/kv` | `kv_test` | done | partial (CI) | partial (CI) |
| db | 3 | `sdk/db` | `db_test` | done | partial (CI) | partial (CI) |
| os (directories, info, secrets, openExternal) | 10 | `sdk/os` | `os_test` | done | partial (CI) | partial (CI) |
| notify | 3 | `sdk/notify` | `RealDunst*` | done (against a service of the test; the portal too) | partial (CI cannot allow notifications, so sending needs a hand) | partial (CI) |
| tray | 3 | `sdk/tray` | `TrayItemAndMenu` | done (against a desktop of the test, on the bus and XEmbed) | partial (CI; clicks need a hand) | partial (CI; clicks need a hand) |
| shortcut | 3 | `sdk/shortcut` | `GUIGlobalShortcut` | done (X11 with real keys; Wayland against a portal of the test) | partial (CI) | partial (CI) |
| app (lifecycle, single instance, open files, deep links) | 6 | `sdk/app` | `app_test`, `NativeE2EFilesGUI` | partial (registering link schemes and file types is open) | partial (CI) | partial (CI) |
| downloads | 4 | `sdk/downloads` | `NativeE2EPageGUI`, `schemedl_test` | done (`krate-native-platform/tests/it/downloads.rs`) | partial (CI) | partial (CI) |
| cookies and site data | 5 | `sdk/cookies` | `NativeE2EPageGUI` | done (`krate-native-platform/tests/it/cookies.rs`) | partial (CI) | partial (CI) |
| page (print, PDF, find, zoom, capture) | 8 | `sdk/page` | `page_test`, `GUIPage` | done (`krate-native-platform/tests/it/contents.rs`; the print dialog needs a hand) | partial (CI; the print dialog needs a hand) | partial (CI; the print dialog needs a hand) |
| media and permission prompts | 12 | `sdk/media` | `manager_test`, `NativeE2EMediaGUI` | done (`krate-native-platform/tests/it/permissions.rs` with devices WebKit makes up; the camera portal against one of the test) | partial (CI; a real camera and the questions of the system need a hand) | partial (CI; the picker for the screen needs a hand) |
| port | 5 | `sdk/port` | `broker_test` | done | partial (CI) | partial (CI) |
| worker | 7 | `sdk/worker` | `supervisor_test`, `NativeE2EProcsGUI` | done (Node and Bun, in `krate-shell/tests/it/binary.rs`; Deno has not run) | partial (CI) | partial (CI) |
| offscreen | 3 | `sdk/offscreen` | `NativeE2EProcsGUI` | done (`krate-native-platform/tests/it/contents.rs`) | partial (CI) | partial (CI) |
| automation | 3 | `sdk/automation` | `NativeE2EProcsGUI` | done (Go's end-to-end test; WebKitGTK has no DevTools protocol) | partial (CI; Safari's Develop menu needs a hand) | partial (the DevTools protocol has no test there yet) |
| extension | 4 | `sdk/extension` | `GUIProcs` | done (WebKitGTK has no extensions: `unsupported`) | partial (written, not tested) | partial (written, not tested) |
| remote | 17 | `sdk/remote`, `platform/caps/remote.go` | `remote_test`, `NativeE2ERemoteGUI` | done (`krate-native-platform/tests/it/remote.rs`, and Go's end-to-end test) | partial (CI; certificates, and proxies of macOS 14, have no test there) | partial (CI; certificates have no test there) |
| badge and progress | 5 | `sdk/badge` | `NativeE2ESystemGUI` | done (against a launcher of the test) | partial (type-checked; nobody has looked at the dock) | partial (type-checked; nobody has looked at the taskbar) |
| screen | 5 | `sdk/screen` | `NativeE2ESystemGUI` | done (one display) | partial (CI) | partial (CI) |
| power | 6 | `sdk/power` | `NativeE2ESystemGUI` | done (services of the test on a private bus; no machine was put to sleep) | partial (type-checked) | partial (type-checked) |
| login | 2 | `sdk/login` | `NativeE2ESystemGUI` | done | partial (type-checked; `SMAppService` needs a signed bundle) | partial (type-checked) |
| theme | 3 | `sdk/theme` | `NativeE2ESystemGUI` | done (a portal of the test) | partial (type-checked) | partial (type-checked) |
| crash | 5 | `sdk/crash` | `NativeE2ESystemGUI` | done | partial (type-checked) | partial (type-checked) |
| updater client | 8 | `sdk/updater`, `updater` | `updater_test` and others | done (`krate-native-update/tests/it`, also with files Go made; `krate-shell/tests/it/binary.rs` with an installed app) | partial (CI has the tests of the crate; no bundle has updated itself there) | partial (CI has the tests of the crate; no installed app has updated itself there) |

### Platform behaviour without an SDK id

| Feature | Go source | Go tests | Status |
| --- | --- | --- | --- |
| Request bridge with streaming bodies and abort | `platform/*/scheme*`, `bridge.go` | `ServeStreamsChunks`, `GUIRequestAbort`, `GUIRequestBodyStress` | partial (mac/win: CI; Linux done, `krate-native-platform/tests/it`) |
| Navigation lock | `platform/*/scheme*` | `GUINavigationLock` | partial (mac/win: CI; Linux done, `krate-native-platform/tests/it`) |
| Release and restore of hidden windows | `platform/*/release*` | `GUIReleaseRestore` | partial (mac/win: CI; Linux done, `krate-native-platform/tests/it/views.rs`) |
| Accessibility names | `platform/*/a11y*` | `WindowIsNamedByItsTitle`, `GUIUIAWindowAndWebview*` | open |
| Window icon | `platform/linux/system.go` and others | `GUIWindowIcon` | done (`Options::icon`; on Linux read back from the window by hand) |
| Missing runtime messages (WebView2, WebKitGTK) | `runtime_missing.go`, `lib.go` | `pure_test` | partial (written, not tested) |

### `krate native` commands

| Command | Go source | Go tests | Status |
| --- | --- | --- | --- |
| `check` (placement, target limits, lean pages, `--scriptc`) | `internal/native/{placement,target,lean,sites}.go`, `runtimes` | `internal/native/*_test.go` | done (`--scriptc` in `src/host/coverage.rs`, tested with a stand-in and never with scriptc) |
| `init` (`--go`) | `internal/native/scaffold` | `NativeInitThenBuild` | done (`src/scaffold.rs`) |
| `dev` (hot reload, `--browser`, `--port`, `--shell`, `--debug-host`) | `internal/build/nativedev*.go` | `NativeDevSession` | done (`src/dev.rs`) |
| `dev --debug-go`, `--debug-addr`, `--debug-config vscode` | `internal/build/nativedebug.go` | `native_debug_test` | done (`src/dev/debug.rs`, and `delve.rs` of the shell) |
| The bundle that a dev run on macOS has, for notifications | `internal/build/nativedevbundle.go` | `nativedevbundle_test` | done (`src/dev/bundle.rs`; has not run on a Mac) |
| `build` (`--out`, `--target`, `--shell`) | `internal/build/nativeapp.go` | `NativeAppBuildsExample` | done (`src/app.rs`) |
| Host code split, TypeScript host bundle | `internal/native/hostts` | `hostts/*_test.go`, `NativeBuildSplitsHostCode` | done |
| Go bindings generator | `internal/native/gobind` | `gobind/*_test.go` | done (`gobind/`, `src/go.rs`) |
| Build functions (`@build`) | `internal/native/bake`, `nativebake.go` | `NativeE2E*` (`e2eCheckBaked`) | done for TypeScript and Go |
| Permission derivation | `internal/native/capability` | `capability/*_test.go`, `NativeBuildDerivesPermissions` | done (`src/capability.rs`) |
| Feature scan (media, WebGL, ...) | `internal/native/features` | `ScanUses` | done (`src/features.rs`) |
| Go toolchain checks and progress | `internal/native/gostep`, `goenv` | `gostep/*_test.go` | written (`src/go/{toolchain,step}.rs`) |
| Bundled host runtimes (Node SEA, Bun, Deno, scriptc) | `internal/native/runtimes` | `runtimes/*_test.go` | done (`src/release/runtimes.rs`); scriptc written and never run |
| `build --release` (one file per target) | `internal/build/nativerelease*.go` | `NativeReleaseE2E*` | done (`src/release.rs`, `krate-native-embed`) |
| App icons | `internal/build/nativeicon.go` | `WriteNativeIcon` | done (`src/app/icon.rs`) |
| `test` | `internal/build/nativetest.go` | `RunNativeTestRunsNodeWithEnvironment` | done (`src/testing.rs`) |
| `profile` (`--memory`, `--browser`, `--idle`) | `internal/build/nativeprofile.go`, `nativememory.go` | `native_memory_test` | done (`src/memory.rs`, `krate-cli/src/native/profile.rs`) |
| `package`: .app, .zip, .dmg, .pkg, universal, MAS | `internal/native/pkg` | `MacAppAndZip`, `PackageUniversalMacApp`, `MASEntitlements*` | done (`src/package/{macos,store}.rs`) |
| `package`: .zip, NSIS, MSIX, Store | `internal/native/pkg` | `WindowsZipAndNSIS`, `PackageStoreMSIX`, `WindowsResourcesLinkAndParse` | done (`src/package/{windows,msix,store}.rs`) |
| `package`: tar.gz, deb, rpm, AppImage, Flatpak, Snap | `internal/native/pkg` | `LinuxTarGzAndDeb`, `FlatpakFinishArgsFollowPermissions` | done (`src/package/{linux,deb,rpm,sandbox}.rs`) |
| `sign`, `notarize` | `internal/native/pkg` | `SignMacAppDeepSignsInnerFirst` | done (`src/package/sign.rs`); notarizing has never run, it needs an account |
| `keygen`, `rollout`, `patch`, update feeds | `cmd/krate/native_update.go`, `pkg` | `PackagedUpdateVerifiesWithUpdaterEndToEnd` | done (`src/package/update.rs`) |
| `plugin init`, plugin resolution and glue | `internal/native/plugins`, `nativeplugins.go` | `plugins/*_test.go` | dropped (section 6); `native.plugins` is KR7256 |
| `doctor` (`--json`) | `internal/native/doctor` | `doctor/*_test.go` | done (`src/doctor.rs`) |

### Go's end-to-end tests on the Rust shell (Linux, 2026-12-22)

Since 2026-12-23 they run on apps that the Rust commands build, with `KRATE_E2E_CLI` naming `krate`
and `KRATE_E2E_SHELL` the shell: all nine in windows and the one in Chromium pass. Only the pages of
`e2eBuildNativeDev` still come from Go.

Run with `KRATE_E2E_SHELL`, all on one build, which has every SDK area. All ten pass:
`NativeE2EGUI`, `NativeE2EChromeGUI`, `NativeE2EFilesGUI`, `NativeE2EPageGUI`,
`NativeE2EViewsGUI`, `NativeE2EMediaGUI`, `NativeE2EProcsGUI`, `NativeE2ESystemGUI`,
`NativeE2ERemoteGUI` and `NativeE2EBrowser` (Chromium). `NativeE2ESystemGUI` also passes with
a session bus in the test display, where the badge is not `unsupported`.

The same build passes the 22 scenarios of `krate-native-platform/tests/it`, and the tests of
host children and workers with Node and with Bun 1.4. Deno has not run.

### What the runners of CI cannot do

- macOS: a window that enters full screen gets `NSWindowWillEnterFullScreenNotification` and
  nothing after it, for as long as the test waits. The scenario `controls` skips the way back
  there and says so. Nobody has seen it on a real Mac yet.
- macOS: the icon service does not answer, so each program waits a minute or more for the
  icon of its first alert. The scenario `dialogs` asks for one first and has longer.
- macOS: `+[NSOpenPanel openPanel]` gives null. The dialog counts as cancelled then, with a line
  in the log, and the scenario ends there.

### Pages of the web

A view of the web is a view like the others for the window, with a `Page`: its
policy, its partition and a secret. Four things keep it away from the app, and each
would do by itself:

1. The engine. Every partition is a web context, data store or browser profile of
   its own. The app's scheme, its scripts and its bridge are not there. On Windows
   the app's address is one of https, so requests for it are refused too.
2. The policy. Every navigation, frame and new window goes through `Page::step`
   or `Core::judge_frame`.
3. The id. It has no permission from before the view exists (`Claim::for_web`).
4. The shell. `Shell::handle` answers a request of such a view with 403, before the
   dev tools, the files and the calls.

The app runs no script there: `Desktop::eval` refuses, so `window.postMessage` and the
dev tools cannot either. What the page sends goes through one function,
`Page::message`.

### Differences from Go on purpose

- On Linux, clipboard reads and dialogs never run a nested main loop: they are
  requests whose answer completes a future. On Windows and macOS a dialog has a loop
  of its own, in which the rest of the app goes on.
- An image on the clipboard is offered in every format GTK can write on the
  machine, from one PNG.
- Adding a view to a hidden window does not show the window.
- A divider dragged to an edge stays there. Go refuses that last position.
- Opening or closing a view and `setLayout` answer when every page of the app in the
  window has its new size, and only then is a new view listed and its event sent. Go
  answers when GTK has laid the widgets out, which a page hears of later: read right
  after the answer, `innerWidth` is wrong in most cases there. `settle.rs` asks the
  pages for their size and takes no time as proof; one that hangs is left behind after
  a second. On Linux the dividers are also placed before the first allocation, so that
  a page is not sent a size in between.
- `setLayout` names views in its errors by the ids of the page.
- A single-instance app holds a file lock next to its socket, so two copies
  that start at once cannot both win. On Windows it is a named pipe. An app that
  starts itself again gives the place up first.
- When every private place for the socket is too long there is no fallback to
  the shared temporary directory; the app starts without the lock.
- The size of a window is that of its content on every system, in the pixels of
  a page: what `setSize` takes is what `state` tells. Go tells the outer size on
  Windows and macOS.
- Menus of Windows run their keys. Go only shows them.
- Message dialogs of Windows have the buttons the app names. File dialogs are
  the current ones of the system and honour the hidden-files option.
- Choosing a radio item takes the mark from the others of its group on every
  system.
- On Windows a window that loses the keyboard to its own page is not blurred.
- macOS: clicking the icon of an app that shows no window brings its main
  window back.
- Policies for context menus belong to their window or view and go with it.
- `setFrameless` and the title bar style are one setting: a window without a
  frame has the style `none`, and a window with a style of its own is not
  decorated, on every system.
- Closing a window that is a sheet, or has one, ends the sheet first. The
  window that was the sheet is hidden, and one that is a sheet already is refused.
- On macOS the traffic lights keep their place when the window is resized or
  leaves full screen.
- WebView2 finds the drag regions of the style in every window, so that a title
  bar that changes later needs no reload.
- `share` answers before the menu is shown, because the menu runs a loop.
- A click on a notification that starts the app on macOS reaches the page: the
  shell listens before the app has launched, not from the first notification on.
- The shortcut portal of Wayland gets a new session for every change: it lets a
  session bind its shortcuts only once. Go binds again in the first one.
- On Windows a click on a notification reaches the running app over a named pipe
  and not as a window message, so it works in the same way as a second launch.
- macOS: WebKit asks for the location with a private method in the versions
  that lack the public one, so the delegate answers both.
- The camera, microphone and location frameworks of macOS are loaded when an app
  first asks about them.
- Positions of displays and windows have the same units, but the size of a window
  is that of its content. `centerWindow` and `ofWindow` therefore take the outer
  frame from the system on macOS and Windows.
- The window of the shell that gets messages on Windows is a hidden top-level one: a
  message-only window does not hear of displays, power and themes.
- Windows stays awake through a power request with the reason in it, which any
  thread can end. Go keeps a thread for `SetThreadExecutionState`.
- The autostart entry of an AppImage names the image and not the program
  inside, which is only mounted while the app runs. `Exec` is escaped twice, as the
  specification asks, or a path with a dollar sign breaks it.
- A panic that ends the shell is reported at once, with its stack. The Rust runtime
  leaves no log for other ends, so a handler for fatal signals (an exception filter
  on Windows) writes the one line that the next start turns into a report. A panic
  in a host function is an error of the caller, and no crash.
- In a crash report `goVersion` is empty unless a Go program wrote it, and the log of a
  dead Go host says `host`, not `shell`.
- A view whose process crashed is loaded again after the engine's callback has
  returned.
- Remote pages: the origin of a message is that of the document that runs. Go on
  Linux takes the address the engine shows, which is already the next page while
  the old one still runs, so a page could speak for the site it goes to. The script
  tells its origin too, and both have to agree.
- The script of a remote page takes `postMessage` and `JSON.stringify` before the page
  runs. In Go the page can replace `window.webkit`, read the secret and give it to
  a frame of another origin.
- What a remote page sends is plain data. Go puts its JSON into the wire format as it
  is, where `{"$b": 1}` stands for a blob and breaks the stream of the app.
- A partition in memory is a directory with a lock on Linux, not one named by a
  process number, which means nothing between two sandboxes.
- On Windows a partition with upper-case letters has a hashed profile name, because
  WebView2 takes `Shop` and `shop` for one profile.
- On macOS an accepted certificate counts for its host and its bytes, not for whatever
  the host shows later.
- A rule that adds headers leaves forms alone, whose body a new request would lose.
  New rules count once the engine has compiled them, or not at all.
- Updates: the program is known from its start. On Linux the system tells where a
  running program is now, and after an update that is the old version, which a
  relaunch would start again.
- A second copy of the app that starts while the first one still shows that a new
  version runs does nothing. Go takes it for a crash and brings the old version back.
- What `state.json` says about replaced files counts only when it is about this
  install. It is in the data directory, where a page with the `fs` permission may write.
- An update is checked again when it is installed, and always keeps the files before
  it. Go keeps none when the app has no state directory, which the shell always has.
- A download asks for the file as it is stored, takes no more than the feed or the
  server says, and allows no redirect to an address without TLS.
- `krate/app.relaunch` starts the AppImage and not the program inside.
- A file from the app origin has the name its answer gives it, and only without one that of
  the link. The standard of HTML and every browser do so, WebView2 as well; Go takes the link first
  on Linux and macOS.
- `window.postMessage`, `navigateView` to a place outside the policy, and dropped files
  are refused for a remote view.
- The permission report has no list of linked SDK areas: the shell is prebuilt and has all
  of them. The ids of the SDK are read from the syntax tree, so one in a comment does not count.
- The program that reads Go host code is built with the toolchain of the project, because
  only that one can read what its own compiler wrote. It is kept in `.krate/native/gobind`.
- The shell puts the params of a URL into the page of a dynamic route, escaped for the place
  they stand in, as `krate serve` does. Go sends a script with every such page that does it in
  the webview.
- `krate native build` leaves the last good app alone until the new UI is built, and refuses
  an output directory whose `app` is something else. Go deletes `app` first, whatever it is.
- A permission that the config does not allow stops the build before the UI is built.
- The shell is not copied to `dist-native/krate-shell` any more, only into the distributable.
  No shell is built from a checkout: `cargo build` puts it next to `krate`, where it is found.
- The program of a worker has its ending in `app.json` on Windows.
- `krate native dev` has one implementation of hot reload with `krate dev`. Go builds all pages
  into the app directory and sends its own messages through the control channel.
- An edit inside of a host function reloads the host code and no page.
- A new build of the Go host always has a new file name while an app is developed, because
  Windows keeps the file of a program that runs. Go moves the old one away first.

## 10. Order of work

1. `krate-native-proto` and the scheme handler, with the golden vectors and the
   security tests of the scheme.
2. The Linux platform layer with one window, and the `krate-shell` binary with
   the dev control channel. First measurement against Go.
3. The JS host, host children and the private SDK socket.
4. SDK areas in the order of the table above, each with its Linux capability.
   After each batch, the matching Go end-to-end test runs with `KRATE_E2E_SHELL`.
5. The CLI: `init`, `check`, `build`, `dev`, `test`; then `--release`,
   packaging, signing and updates; then `doctor` and `profile`.
6. macOS and Windows layers, and the CI jobs that run the GUI tests there.
7. Second measurement. Cut-over is a separate decision, taken when no row is
   open.

## 11. Measurements

Method: `packages/native/BUDGETS.md` (cold start to the first load event;
memory of the process tree 5 s after load; size of the stripped binary).
Five runs per shell and app, the shells taking turns, Linux x86-64, on a
private X display.

First measurement, 2026-12-22. The machine was busy (load 17 to 29 on 12
cores), so the start times spread widely and only say that the Rust shell is
not slower. Memory is steadier. The Rust shell had the platform layer, both
hosts and the dev tools, but no SDK areas yet, so its size will grow with
SQLite and the rest.

| | Go | Rust |
| --- | --- | --- |
| Stripped binary | 17,993,993 bytes | 6,497,624 bytes |
| Blank page: start, fastest and median | 1785 / 2521 ms | 1437 / 1510 ms |
| Blank page: shell process, private dirty and PSS | 25.8 / 82.1 MB | 22.0 / 69.6 MB |
| Blank page: process tree, private dirty and PSS | 54.4 / 184.8 MB | 48.8 / 170.6 MB |
| TypeScript host: start, fastest and median | 1252 / 2202 ms | 1134 / 1576 ms |
| TypeScript host: shell process, private dirty and PSS | 27.0 / 86.5 MB | 22.5 / 71.7 MB |
| TypeScript host: process tree, private dirty and PSS | 54.4 / 188.2 MB | 51.3 / 174.6 MB |

A second measurement on a quiet machine is due when the table is done.

Sizes of releases, 2026-12-23, Linux x86-64, stripped, `--profile shell`. Go's are
those of its documentation. Rust's shells have every SDK area but those named,
where Go linked only the areas that an app used.

| | Go | Rust |
| --- | --- | --- |
| TypeScript host code and SQLite | 15.04 MB | 12.31 MB |
| TypeScript host code | not in the table | 10.75 MB |
| SQLite | not in the table | 10.71 MB |
| Neither, no host code | not in the table | 9.15 MB |
| Go host code only | 8.04 MB | about 11.9 MB: 9.15 MB and a host of 2.7 MB in the archive |

The last row is the price of a host that is a process of its own: its Go runtime
and packages come on top of the shell. The ordinary release profile gives
16.56 MB for the first row.

TypeScript host code on both shells, 2026-12-23: the same app in browser mode,
medians of seven rounds in turns, on a machine with other work (load 5 to 25, so
read the ratios and not the times). Go runs QuickJS translated to Go, Rust the C
one. A call is one HTTP request, whose cost is in the numbers.

| | Go | Rust | |
| --- | --- | --- | --- |
| Start without host code | 35.4 ms | 16.9 ms | 2.1x |
| Start with the VM | 53.9 ms | 20.2 ms | 2.7x |
| A small call | 0.87 ms | 0.70 ms | 1.2x |
| 0.48 MB of JSON in | 169.9 ms | 30.6 ms | 5.6x |
| 0.48 MB of JSON in and out | 614.6 ms | 93.1 ms | 6.6x |
| 5 million steps of arithmetic | 2124 ms | 309 ms | 6.9x |
| Sort of 100,000 objects | 708 ms | 302 ms | 2.3x |
| 1 million characters built and split | 1558 ms | 352 ms | 4.4x |
| Private memory, VM loaded | 4.9 MB | 1.7 MB | |
| Private memory right after a sort and the text | 5.4 MB | 21.3 MB | |
| Private memory once idle, 12 s later | 5.4 MB | 1.9 MB | 2.8x |

The C heap keeps what is freed after a burst. A VM that has had no call for a
second therefore collects its cycles and gives the free heap back to the system
(`vm::Idle`, `memstat::trim`): `malloc_trim` with glibc, the pressure relief of the
zones on macOS, `HeapSetInformation` and `HeapCompact` on Windows. Under calls that
never stop only the heap is trimmed, every 30 s. Timers alone do not keep it from
cleaning up. An idle VM without timers has nothing due and sleeps.

## 12. The commands: what is left

`krate native` itself has no Rust yet but its config block (`krate-config::native`).
Sizes are lines of Go without tests, and a guess for Rust from what this port has
needed so far, about six lines for ten.

| Step | What | Go source (lines) | Rust | Builds on |
| --- | --- | --- | --- | --- |
| 1 | `check`: where host code is, what the target forbids, lean pages | `internal/native/*.go` (2,400) | 1,400 | the parser and diagnostics of `krate-frontend` |
| 2 | TypeScript host code: split, stubs, types, one bundle with its source map, build functions | `hostts`, `bake`, `nativehost.go`, `nativebake.go` (4,600) | 2,700 | step 1; stubs go in through `krate_bundler::sources::ModuleSource`, the host bundle through rolldown |
| 3 | Go host code: bindings, compiling, progress, Delve | `gobind`, `gostep`, `goenv`, `nativegosetup.go` (3,900) | 800 | step 2; see below |
| 4 | `build` and `init`: the app directory, `app.json`, permissions from the code, webview features, icon, workers, prebuilt shell | `nativeapp.go`, `capability`, `features`, `nativeprocs.go`, `nativeshell.go`, `scaffold` (2,600) | 1,600 | step 2, `krate-native-proto` |
| 5 | `dev`: hot reload in windows and in the browser, host reload, `--debug-host` | `nativedev*.go`, `nativedebug.go` (1,500) | 900 | step 4; `krate-dev` has to hand its messages to the control channel and not to a socket |
| 6 | `test` | `nativetest.go` (375) | 250 | step 4 |
| 7 | `build --release`: one file for each target, bundled runtimes, report | `nativerelease*.go`, `runtimes`, `nativescriptc.go` (2,000) | 1,300 | step 4, and the embedded app of the shell (section 6), which is open too |
| 8 | `package` for Linux: tar.gz, deb, rpm, AppImage, Flatpak, Snap | `pkg` (2,900 with what all systems share) | 1,800 | step 7 |
| 9 | `package` for Windows: zip, NSIS, MSIX, Store, resources | `pkg` (1,400) | 900 | step 8 |
| 10 | `package` for macOS: app, zip, dmg, pkg, App Store, universal | `pkg` (1,000) | 700 | step 8 |
| 11 | `sign`, `notarize` | `pkg/sign.go`, `signer.go` (600) | 400 | steps 9 and 10 |
| 12 | `keygen`, `rollout`, `patch`, feeds | `pkg/update.go`, `native_update.go`, the generating half of `updater` (1,100) | 700 | `krate-native-update`, which has the formats, the signatures and the reading half |
| 13 | `doctor`, `profile --memory` | `doctor`, `nativedoctor.go`, `nativememory.go`, `nativeprofile.go` (1,500) | 900 | step 4 |

All steps are done.

How signing works (`src/package/{sign,store,update}.rs`): `package` writes the app as it is
installed into `packages/<os>-<arch>` and makes everything else of that directory. `--sign`
signs there first, and `sign` and `notarize` go on from there without the build. A store
variant starts from the build again: the updater and its permission leave the manifest inside
the program, before the two processors are joined, and it has a directory of its own
(`mas-<arch>`). What differs from Go on purpose:

- The archives are made once, after signing and notarizing, and not twice.
- `osslsigncode` gets the password in a file, and signtool is found in the SDK of Windows.
- `notarize` signs the new disk image again. Go left it without a signature.
- A package for the Microsoft Store is not read back and checked: it has the names of the
  config, which are checked before. The tests read it back.
- No update file and no feed comes with a store variant alone.

Patches: `krate_native_update::patch::make`, with bsdiff and a suffix array by induced
sorting in `diff.rs` (Go sorted by doubling). Files that Go's updater reads and the other way
round: the format did not change. `KRATE_UPDATER_FEED` names another feed, for tests, and only
where `KRATE_UPDATER_ALLOW_HTTP` counts too: an app with `native.debug`, started with `--dev`.

What only real accounts can show: that Apple notarizes an app and Gatekeeper opens it without
a word; that App Store Connect takes the `.pkg` with a real profile; that SmartScreen knows a
certificate; that Partner Center takes the `.msixupload`.

How a build works: `Code::read` takes the host code out of the UI, `krate-build` builds the UI
with `Builder::overlays` in the place of the files that had any (its cache knows them by their
new text), and `app/manifest.rs` writes the rest. `Builder::overlays` is also what tells the
site builder that it builds an app.

How `dev` works: three processes. `krate` runs the dev server of `krate dev` in itself, on a
loopback port, and asks `krate_native::dev::Dev` about every batch of changed files before a
page is built from them (`krate_dev::HostChanges`). `Dev` splits the project again, writes
what the shell needs into `.krate/native/dev/app`, tells the shell to reload its script or to
restart the Go host, and gives the dev server the files that are changes for the UI: not those
whose text without host code stayed the same. The shell gets `--pages <url>` and asks the dev
server for everything but host calls (`scheme/upstream.rs`), so lazy builds, the overlay, text
patches and the log are those of `krate dev`. It turns the event stream of the server into the
frames that the overlay reads in an app. Go files are read again only when one of them, or
what the UI imports of them, changed: that takes the go command.

`test` builds as `dev` does but with every page, bundles the test files one by one with their
packages left out, and leaves the rest to the test runner of Node.

The flags and the help of the commands (1,300 lines of Go) come with each step. After
that the platform packages ship the Rust shell, `scripts/native-smoke.mjs` runs on it,
and Go's remaining tests of the commands are ported or dropped.

The table is in the order of the port (decided 2026-12-22): Go host code comes right after
TypeScript host code, because the first app to move has a Go host. After step 5 Go's
end-to-end tests run on the Rust commands and the Rust shell together.

Two decisions of 2026-12-22:

- **Go bindings.** Go finds the functions and types of host code with its own type checker,
  which Rust does not have. That analysis stays a small Go program, which `krate` carries as
  source and runs with the Go toolchain of the user. Whoever has Go host code needs that
  anyway, and nobody else gets it.
- **`profile` without `--memory`.** `native.release.pgo` stays for the host child, the only
  part of a release that Go links. The command says that, and that it collects no profile
  of the shell any more.
