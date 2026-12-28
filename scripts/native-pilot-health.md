# Pilot Note update checks

Build the SDK with Node 22, install Playwright Chromium and use a platform
package with its matching SDK checkout. From the root of this repository
run the following commands on an isolated desktop.

```sh
pnpm install --frozen-lockfile
pnpm --filter @krate/runtime --filter @krate/app build
node node_modules/playwright/cli.js install --only-shell chromium
KRATE_NATIVE_GUI=1 KRATE_PILOT_FEED=1 node scripts/native-pilot-health.mjs \
  /absolute/path/to/core-darwin-arm64 /matching/release/checkout/packages > health.json
```

Use the package for the machine running the test. Use Git Bash on Windows.
On Linux prefix the node command with
`crates/krate-native-platform/tests/on-display.sh` to start Xvfb and Openbox.
The second argument points to a built directory containing `core`, `app`
and `runtime`. It defaults to `packages` in the current directory.
The probe copies the fixture and its SDK files to a temporary directory.
It creates a separate home for each case and deletes the temporary key,
application and homes on exit.

## What should happen

The fixture in `scripts/fixtures/pilot-note` sets `confirm: 'app'`. On hydration
it reads the saved value, waits for a render, checks the editor contents
and asks the host to reread the note and acknowledge it. A pending update
also needs the note to exist. This pilot assumes enrollment includes saving
a note. A fresh installation can start with no note and a saved empty string
is a valid note.

The test builds versions 1.0.0 and 1.1.0 as embedded native releases. For
the negative cases it installs both binaries and seeds the pending state
so a second start can exercise the real rollback path. Chromium connects
to the app in browser mode to count calls at the wire boundary.

| Case | Expected result |
| --- | --- |
| Served page with JavaScript disabled | The page stays at Opening and sends no calls. |
| Unreadable note, absent note during an upgrade or failed host acknowledgment | No confirmation. Save stays disabled. |
| Second start after any failed check | Version 1.0.0 is restored byte for byte. Version 1.1.0 is excluded. |
| Successful upgrade and reload | One confirmation after load, host acknowledgment and pending status. Reload adds none. |
| Ordinary start | No confirmation. |

The optional `KRATE_NATIVE_GUI=1` case opens the native CPU window with QuickJS.
It checks for a frame, script execution, host acknowledgment, preserved note
and cleared pending state. A second host marker, written only after
`markHealthy()` resolves, distinguishes an actual confirmation from an
ignored or stale pending record. Browser mode also records the call sequence.

## Private feed rehearsal

`KRATE_PILOT_FEED=1` also creates a local package feed and a temporary
updater signing key. Only the initial test app has debugging enabled to
allow a loopback HTTP feed override. The updated app has the normal release
configuration. The test saves a synthetic note in the older app, checks a
paused feed, rejects a corrupted archive, breaks a download, checks the
old installation and saved note, then resumes the transfer from a nonzero
offset. It applies the package, reopens the note, and checks confirmation.
Use only this throwaway feed with the fixture.

An updater signature verifies the update archive. Production signing,
notarization, clean installation, human accessibility review and a separate
rescue installer each require their own evidence. Neither this script nor
its workflow modifies any production feed, tag or registry.
