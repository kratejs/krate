# @krate/primitives

Unstyled Krate UI controls. Use the same components as `@krate/components`
with your own stylesheet. Install alongside a matching `@krate/runtime`.

```tsx
import { Dialog } from '@krate/primitives/dialog';

export default function Example() {
  return (
    <Dialog label="Details">
      <Dialog.Trigger>Details</Dialog.Trigger>
      <Dialog.Content class="panel">
        <Dialog.Title>Details</Dialog.Title>
        <Dialog.Close>Close</Dialog.Close>
      </Dialog.Content>
    </Dialog>
  );
}
```

The root entry point also exports the primitives by name. Krate compiles
these TSX sources directly. Some controls use structural CSS for visibility,
positioning and scrolling. No colour tokens or theme are imported.

See the [component reference](https://krate.js.org/docs/reference/component-library/)
for the controls and utility APIs.

## Checking behaviour and payload

Build the workspace runtime and Rust CLI, install the Playwright browser,
then run from the repository root.

```sh
node packages/primitives/browser/check.mjs target/debug/krate-rs
```

Set `KRATE_BROWSER=firefox` or `KRATE_BROWSER=webkit` to change engines.
The harness builds temporary routes, serves the output through Playwright
request interception and runs axe-core after recording script sizes. Each
limit in `browser/budgets.json` is the sum of gzip bytes for inline scripts
and unique external scripts loaded or preloaded by that example. The shared
runtime and idle router count on each route that needs them. Zero means no JavaScript.
These are fixture budgets. Different component trees, handlers and build
settings can change the emitted chunks.

Check focus order, zoom, forced colours and screen-reader announcements in
the final application theme. A clean automated scan covers only the states
and rules exercised by the tests.
