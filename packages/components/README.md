# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/components

Accessible UI components for Krate, in the style of shadcn/ui.

[![npm](https://img.shields.io/npm/v/@krate/components?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/components) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Every component](https://krate.js.org/docs/reference/component-library/) · [Theming](https://krate.js.org/docs/guides/theming/) · [How they work without JavaScript](https://krate.js.org/docs/core-concepts/css-signals/)

## Install

```sh
npm install @krate/components @krate/runtime
```

## Example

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

Tabs, accordions, dialogs and popovers add no JavaScript to the page. A few that need it, such as
`Select`, `Command` and `Tooltip`, hydrate.

## What is in it

| For | What there is |
|---|---|
| **Layout and content** | `Alert`, `Aside`, `Avatar`, `Badge`, `Breadcrumb`, `Button`, `Card`, `CardGrid`, `Code`, `FileTree`, `LinkButton`, `LinkCard`, `Pagination`, `ScrollArea`, `Separator`, `Sidebar`, `Skeleton`, `Steps`, `Table`, `Tabs`, `ThemeToggle`, `VirtualList` |
| **Forms** | `Checkbox`, `FileUpload`, `Form`, `Input`, `Label`, `NumberField`, `OTPField`, `PasswordToggleField`, `RadioGroup`, `Select`, `Slider`, `Switch`, `Textarea`, `Toggle`, `ToggleGroup` |
| **Overlays and menus** | `Accordion`, `AlertDialog`, `Collapsible`, `Command`, `CommandDialog`, `ContextMenu`, `Dialog`, `DropdownMenu`, `HoverCard`, `MenuBar`, `NavigationMenu`, `Popover`, `Sheet`, `Toast`, `Toolbar`, `Tooltip` |
| **Functions** | `toast()`, `confirm()` |

## Good to know

- Parts have dotted names: `Tabs.Trigger`, `Dialog.Content`, `Table.Row`.
- The `value` of a part must be a literal, because the compiler connects the parts.
- Set `--krate-primary` to change the colour.
- Import one component alone with its own path: `@krate/components/button`.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
