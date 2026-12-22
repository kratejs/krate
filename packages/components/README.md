# @krate/components

The built-in UI kit for [Krate](https://krate.js.org): accessible components in
the style of shadcn/ui, written in TSX against the Krate runtime. Use it in
Krate apps and docs sites; it is also what the default docs theme builds on.

Interactive components (tabs, accordion, dialog, popover, and similar) are
built on Krate's compiler-erased CSS signals, so they add no page JavaScript.
A few (for example `Select`, `MultiSelect`, `Command`, `Tooltip`) use runtime signals or event
handlers and hydrate on the page.

## Install

```sh
npm install @krate/components @krate/runtime
```

`@krate/runtime` is a peer dependency. Node 20 or newer.

## Usage

```tsx
import { Button, Card, CardGrid, Tabs } from "@krate/components";

export default function Page() {
  return (
    <CardGrid>
      <Card title="Install">
        <Button variant="outline" size="sm">Copy command</Button>
      </Card>
      <Card title="Options">
        <Tabs defaultValue="a">
          <Tabs.List>
            <Tabs.Trigger value="a">A</Tabs.Trigger>
            <Tabs.Trigger value="b">B</Tabs.Trigger>
          </Tabs.List>
          <Tabs.Content value="a">First panel</Tabs.Content>
          <Tabs.Content value="b">Second panel</Tabs.Content>
        </Tabs>
      </Card>
    </CardGrid>
  );
}
```

Compound components are used with dotted parts (`Tabs.Trigger`, `Dialog.Content`,
`Table.Row`), and part `value`s must be literals so the compiler can wire them
at build time. Importing from the root pulls in `tokens.css`; override
`--krate-primary` to recolour.

## What is included

- Layout and content: `Sidebar`, `Card`, `CardGrid`, `LinkCard`, `LinkButton`, `Button`,
  `Badge`, `Code`, `Aside`, `Alert`, `FileTree`, `Steps`, `Tabs`, `Table`, `VirtualList`,
  `Breadcrumb`, `Pagination`, `ThemeToggle`, `Skeleton`, `Separator`, `ScrollArea`, `Avatar`.
- Form controls: `Input`, `Textarea`, `Label`, `Form`, `Checkbox`, `RadioGroup`,
  `Switch`, `Slider`, `Select`, `NumberField`, `FileUpload`, `OTPField`, `PasswordToggleField`, `Toggle`,
  `ToggleGroup`.
- Overlays and navigation: `Accordion`, `Collapsible`, `Dialog`, `AlertDialog`,
  `Sheet`, `Popover`, `Tooltip`, `HoverCard`, `DropdownMenu`, `ContextMenu`,
  `MenuBar`, `NavigationMenu`, `Command`, `CommandDialog`, `Toolbar`, `Toast`.
- Functions for event handlers: `toast()` and `confirm()`.

Each component is also importable on its own through the subpath exports in
`package.json`, for example `@krate/components/button` or
`@krate/components/dialog`.

## Docs

- [Component library](https://krate.js.org/docs/reference/component-library/) - every component and its props
- [Theming components](https://krate.js.org/docs/guides/theming/)
- [CSS signals](https://krate.js.org/docs/core-concepts/css-signals/) - how the zero-JS components work
- [Built-in components](https://krate.js.org/docs/features/built-in-components/) - `Head`, `Link`, `Image` and others that need no import

## License

Apache-2.0
