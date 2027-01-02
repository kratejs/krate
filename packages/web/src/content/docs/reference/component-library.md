---
title: Component Library
description: The @krate/components UI kit.
order: 3
---

# Component Library

`@krate/components` is a shadcn/ui-style set of accessible UI components built
on the Krate runtime. To recolour them, override `--krate-primary` - see
[Theming Components](/docs/guides/theming/).

```tsx
import { Button, Card, CardGrid, Badge, Aside, Steps, Tabs, Tooltip } from '@krate/components';
```

## Unstyled primitives

Install `@krate/primitives` alongside the matching version of `@krate/runtime`
to use the controls with your own CSS. The components package already depends
on primitives. Existing styled imports continue to work.

```tsx
import { Dialog } from '@krate/primitives/dialog';
import { Switch } from '@krate/primitives/switch';

export default function Preferences() {
  return (
    <Dialog label="Preferences">
      <Dialog.Trigger>Preferences</Dialog.Trigger>
      <Dialog.Content class="settings-panel">
        <Dialog.Title>Preferences</Dialog.Title>
        <Switch name="reminders">Email reminders</Switch>
        <Dialog.Close>Done</Dialog.Close>
      </Dialog.Content>
    </Dialog>
  );
}
```

Use the same props and compound parts documented below. For example, the
root is `<Dialog>` and the trigger is `<Dialog.Trigger>`. These are Krate APIs.
The package does not require the Radix packages or the React runtime.

| Group | Named exports from `@krate/primitives` |
| --- | --- |
| Disclosure and navigation | Accordion, Collapsible, Menubar, NavigationMenu, Tabs, Toolbar |
| Overlays | AlertDialog, ContextMenu, Dialog, DropdownMenu, HoverCard, Popover, Toast, Tooltip |
| Fields | Checkbox, Form, Label, OneTimePasswordField, PasswordToggleField, RadioGroup, Select, Slider, Switch, Toggle, ToggleGroup |
| Display | AspectRatio, Avatar, Progress, ScrollArea, Separator |
| Additional controls | Button, Command, CommandDialog, Input, NativeSelect, Textarea |

Individual entry points use kebab case, such as
`@krate/primitives/radio-group`. The existing `MenuBar` and `OTPField` names
also work from the root. Import `NativeSelect` from the root or `/select`.

| Utility | Behaviour |
| --- | --- |
| `AccessibleIcon` | Give a non-interactive icon a `label`. Its children are hidden from assistive technology. |
| `DirectionProvider` | Render a wrapper with `dir="rtl"` or `dir="ltr"`. Portals inherit direction at their DOM destination. |
| `DismissableLayer` | Mount while open. Close it in `onDismiss` on Escape, pointer down outside or focus outside. Use `DismissableLayer.Branch` to treat external subtrees as part of the layer. |
| `FocusScope` / `FocusGuards` | Trap, loop and restore focus with invisible document-edge focus guards. |
| `Portal` | Mount children into `document.body` after hydration or provide a DOM `container`. |
| `Presence` | Keep animated elements mounted until exit animations finish (`forceMount`, `onEnter`, `onExitComplete`). |
| `Primitive` | Polymorphic element factories (`Primitive.div`, `Primitive.button`, ...) with `asChild`. |
| `RovingFocusGroup` | Maintain a single tab stop across a collection with `orientation`, `dir` and `loop`. |
| `Slot` / `Slottable` | Merge attributes, styles, events and refs onto a single child element (or a `<Slottable>` target surrounded by siblings). |
| `VisuallyHidden` | Keep text accessible while hiding it visually. |

Provide focus indicators, spacing, colours and overlay placement in your
stylesheet. Primitives retain the `krate-*` class hooks.
They include structural CSS where needed for behaviour such as
scrolling, hiding closed menus and positioning aspect-ratio content.
Theme selectors apply to every matching element on the page, so importing
the styled and unstyled versions of the same control shares those styles.

### Composition and state

Use a single focusable child for a slotted trigger. Keep the native button
type explicit inside forms. A child's cancelled click leaves the scope alone.

```tsx
import { Dialog, DialogTrigger, DialogContent } from '@krate/primitives/dialog';

<Dialog.Root>
  <DialogTrigger asChild>
    <button class="edit" type="button">Edit project</button>
  </DialogTrigger>
  <DialogContent>
    <Dialog.Title>Edit project</Dialog.Title>
    <Dialog.Close>Done</Dialog.Close>
  </DialogContent>
</Dialog.Root>
```

The regular trigger uses a label tied to a CSS signal. Pointer activation
works before the keyboard helper runs. A slotted trigger keeps the child
element and needs the helper to activate the signal. Use literal values for
CSS scope options. Tabs expose `data-state="active"` or `"inactive"` and
disclosures use `"open"` or `"closed"`. Style native controls with
`:checked`, `:disabled` and `:focus-visible`. Toggle exposes
`aria-pressed` and `data-state="on"` or `"off"`.

For controlled components, pass the current value and update it from the
callback. Passing only the default lets the component own subsequent changes.
Use `open`, `defaultOpen` and `onOpenChange` for dialogs and popovers,
`value`, `defaultValue` and `onValueChange` for Tabs and Select, and
`pressed`, `defaultPressed` and `onPressedChange` for Toggle. Checkbox and
Switch accept `checked`, `defaultChecked` and `onCheckedChange`. Omit
callbacks and controlled props to keep native inputs script-free.

### Compound fields

Give each slider thumb a distinct accessible name. The range submits one
value per thumb in order. Read both with `new FormData(form).getAll("price")`.
Use `onValueChange` for live feedback and `onValueCommit` for work that
should run when the pointer is released or a keyboard adjustment finishes.

```tsx
import { Select, Slider } from '@krate/primitives';

export default function Filters() {
  return (
    <form>
      <Select.Root name="sort" defaultValue="new">
        <Select.Trigger aria-label="Sort order"><Select.Value /></Select.Trigger>
        <Select.Portal>
          <Select.Content>
            <Select.Viewport>
              <Select.Item value="new"><Select.ItemText>Newest</Select.ItemText></Select.Item>
              <Select.Item value="old"><Select.ItemText>Oldest</Select.ItemText></Select.Item>
            </Select.Viewport>
          </Select.Content>
        </Select.Portal>
      </Select.Root>
      <Slider.Root name="price" defaultValue={[20, 80]} minStepsBetweenThumbs={5}>
        <Slider.Track><Slider.Range /></Slider.Track>
        <Slider.Thumb aria-label="Minimum price" />
        <Slider.Thumb aria-label="Maximum price" />
      </Slider.Root>
    </form>
  );
}
```

Select keeps the closed list mounted and inert so the trigger can display
the selected text and match typed letters before the first opening.
With a controlled `value`, update the value in your change handler to accept a
selection. Escape closes the list and returns focus to the trigger.

Use `<Slider label="Volume" />` for a native single range without client
script. Compound ranges, portalled fields and gesture handlers load client
code. Use `Toast.Root` inside `Toast.Provider` for provider timing and swipe
settings. Plain `Toast` with no interactive options uses a small close handler.

### Radix API and behaviour comparison

This matrix describes the Krate entry points. Similar names do not guarantee
identical props or behaviour. Keep the native input for form controls. A
consumer can compose the label, indicator or surrounding field separately.

| Radix family | Krate composition | Behaviour and limits |
| --- | --- | --- |
| Accordion | Root, Item, Header, Trigger, Content | `type="single"` or `"multiple"`, `collapsible`, `orientation`, `disabled`, literal values, `--krate-accordion-content-height`/`width` |
| Alert Dialog | Root, Trigger, Portal, Overlay, Content, Title, Description, Action, Cancel | Modal focus, Cancel autofocus priority, Escape/focus callbacks, outside clicks ignored |
| Aspect Ratio | Root (`AspectRatio`) with `ratio` | One content wrapper or a slotted child |
| Avatar | Root, Image, Fallback or `src`/`fallback` shorthand | `onLoadingStatusChange`, `delayMs`, coordinated image/fallback state, zero-JS fallback shorthand |
| Checkbox | Root, Indicator | Native boolean control, `checked="indeterminate"`, `forceMount`, `data-state`/`data-disabled` |
| Collapsible | Root, Trigger, Content | CSS disclosure with `disabled`, `forceMount`, `--krate-collapsible-content-height`/`width` |
| Context Menu | Root, Trigger, Portal, Content, Group, Item, CheckboxItem, RadioGroup, RadioItem, ItemIndicator, Sub, SubTrigger, SubContent, Label, Separator, Arrow | Right click, touch long-press, Shift+F10, controlled state, typeahead, submenus, collision positioning |
| Dialog | Root, Trigger, Portal, Overlay, Content, Title, Description, Close | Modal and `modal={false}` nonmodal mode, Escape/outside/autofocus callbacks, focus return |
| Dropdown Menu | Root, Trigger, Portal, Content, Group, Item, CheckboxItem, RadioGroup, RadioItem, ItemIndicator, Sub, SubTrigger, SubContent, Label, Separator, Arrow | Arrow keys, typeahead, submenus, outside dismissal, collision positioning |
| Form | Root, Field, Label, Control, Message, ValidityState, Input, Textarea, Submit, ErrorSummary | Native zero-JS submission or composable Radix validation matching (sync/async) and server error clearing |
| Hover Card | Root, Trigger, Portal, Content, Arrow | Controlled state, `openDelay`/`closeDelay`, hover, focus, Escape, collision positioning |
| Label | Root (`Label`) with `htmlFor` | Native association |
| Menubar | Root, Menu, Trigger, Portal, Content, Group, Item, CheckboxItem, RadioGroup, RadioItem, ItemIndicator, Sub, SubTrigger, SubContent, Label, Separator, Arrow | Arrow navigation across top-level triggers, submenus, typeahead, `loop`, `dir` |
| Navigation Menu | Root, List, Item, Sub, Trigger, Content, Link, Indicator, Viewport | CSS panels, active links, `--krate-navigation-menu-viewport-width`/`height`, directional `data-motion` |
| One Time Password Field | Root, Input, HiddenInput or shorthand | Controlled/uncontrolled values, `validationType`, `sanitizeValue`, `autoSubmit`, `orientation`, `onInvalid` |
| Password Toggle Field | Root, Input, Toggle, Icon, Slot or shorthand | Controlled/uncontrolled `visible`, visibility callbacks |
| Popover | Root, Trigger, Anchor, Portal, Content, Arrow, Title, Description, Close | Nonmodal or `modal`, collision positioning, Escape/outside/autofocus callbacks |
| Progress | Root, Indicator | Native zero-JS `<progress>` or compound `Progress.Indicator` with `getValueLabel` and `data-state` |
| Radio Group | Root, Item, Indicator | Native arrow keys, `orientation`, `loop`, `dir`, form name and validation |
| Scroll Area | Root, Viewport, Scrollbar, Thumb, Corner | Native zero-JS scrollbars by default, or custom scrollbars with `type` visibility modes and thumb drag |
| Select | Root, Trigger, Value, Icon, Portal, Content, Viewport, Group, Label, Item, ItemText, ItemIndicator, Separator, ScrollUpButton, ScrollDownButton, Arrow or `options` shorthand | Both full compound tree with typeahead/positioning and searchable `options` shorthand (plus `NativeSelect`) |
| Separator | Root (`Separator`) with `orientation` | Decorative or semantic |
| Slider | Root, Track, Range, Thumb or native shorthand | Zero-JS native range for single-thumb shorthand, or multi-thumb ranges, vertical, inverted, `minStepsBetweenThumbs`, `onValueCommit` |
| Switch | Root, Thumb | Native checkbox with switch semantics, `data-state` and `data-disabled` |
| Tabs | Root, List, Trigger, Content | `activationMode="automatic"|"manual"`, `orientation`, `dir`, `loop`, `forceMount`, standalone lightweight `csstabs.js` boot |
| Toast | Provider, Viewport, Root, Title, Description, Action, Close (plus imperative `toast()`) | Swipe-to-dismiss gestures, pause/resume timers, F8 viewport hotkey, minimal-JS standalone `<Toast>` |
| Toggle | Root (`Toggle`) | Pressed button, `asChild`, minimal-JS uncontrolled path |
| Toggle Group | Root, Item (plus `ToggleGroupMultiple`) | Unified `type="single"|"multiple"`, `orientation`, `loop`, `disabled` |
| Toolbar | Root, Button, Link, Group, Separator, ToggleGroup, ToggleItem | Roving tab stop, integrated toggle groups, `orientation`, RTL and optional looping |
| Tooltip | Provider, Root, Trigger, Portal, Content, Arrow | `delayDuration`, `skipDelayDuration`, `disableHoverableContent`, controlled state, collision positioning |

`OverlayPortal` keeps compiler-generated controller inputs in their original CSS
scope while mounting panels into `document.body` (or a custom `container`), so
portalled CSS-scope overlays stay synchronized. Use `computePosition`,
`placeOverlay` or `positionOverlay` for custom floating surfaces.

Browser tests exercise representative compiled examples. Check the final
theme with keyboard navigation, zoom, forced colours and a screen reader,
including the announcement of validation errors and changes in live regions.

## Layout & content

| Component | Description | Props |
|-----------|-------------|-------|
| `Card` | Card container with title and children | `title`, `titleAs`, `class`, `className`, `id` |
| `CardGrid` | Responsive grid of cards | `class`, `className`, `id` |
| `LinkCard` | Card that renders as a link | `title`, `href`, `icon`, `class`, `className`, `id` |
| `LinkButton` | Button that renders as a link | `href`, `variant` (`primary`, `secondary`, `outline`, `ghost`, `destructive`), `size`, `icon`, `iconPosition`, `target`, `rel`, `class`, `className`, `id` |
| `Button` | `<button>` with variants, sizes, and `asChild` | `variant`, `size`, `type`, `loading`, `asChild`, and every `<button>` attribute |
| `Badge` | Small status/label pill (variants + sizes) | `variant`, `size`, `class`, `className`, `id` |
| `Code` | Code block with highlighting that follows light and dark, also for text that changes at run time ([guide](/docs/guides/code-highlighting/)) | `lang`, `title`, `showCopy`, `highlight` |
| `Aside` | Callout / aside box | `type`, `title`, `icon`, `class`, `className` |
| `Alert` | Inline alert with title/description and variants | `variant`, `title`, `class`, `className`, `id` |
| `FileTree` | File tree display (`FileTree.Item`/`FileTree.Folder`) | `class`, `className` |
| `Steps` | Ordered steps (`Steps.Step`) with numbered indicators | `class`, `className` |
| `Tabs` | Tabbed panels (`Tabs.List`/`Tabs.Trigger`/`Tabs.Content`) | `defaultValue`, `class`, `className` |
| `Table` | Accessible table (`Table.Header`/`Table.Body`/`Table.Row`/`Table.Head`/`Table.Cell`/`Table.Caption`/`Table.Footer`) | `class`, `className`; the table and each part take every attribute of their element (`aria-sort`, `style`, `data-*`) |
| `Breadcrumb` | Breadcrumb trail (`Breadcrumb.List`/`Breadcrumb.Item`/`Breadcrumb.Link`/`Breadcrumb.Page`/`Breadcrumb.Separator`) | `class` |
| `Pagination` | Prev/next + page links (pair with `paginationRange`) | `page`, `total`, `window`, `hrefPrefix`, `param`, `class`, `id`, `className` |
| `Skeleton` | CSS shimmer placeholder | `class` |

## Form controls

These take every attribute and event of the element they render; the table lists
only the props of their own. See [Native attributes](#native-attributes).

| Component | Description | Props |
|-----------|-------------|-------|
| `Checkbox` | Checkbox input | `label` |
| `RadioGroup` | Native radio inputs (`RadioGroup.Item`) | `defaultValue`, `name`, `disabled`, `required`, `label`; Item: `value` |
| `Switch` | Toggle switch | `label` |
| `Slider` | Range slider (only one that passes a handler hydrates) | `label`, `min` (0), `max` (100), `step` (1), `defaultValue` (0) |
| `Select` / `NativeSelect` | Searchable select / native `<select>` | Select: `options`, `placeholder`, `name`, `label`, `defaultValue`, `disabled`, `id`, `onValueChange`; NativeSelect: `options` or `<option>` children, `placeholder`, `label` |
| `MultiSelect` | Searchable select for several values, shown as removable tags | `options`, `defaultValue`, `name`, `label`, `placeholder`, `max`, `onValueChange`, `texts` |
| `Input` | Text input | - |
| `Textarea` | Multi-line text input | `rows` (3), `autoGrow`, `maxRows`, `showCount`, `countText` |
| `Label` | Form label | `disabled`, `required` |
| `Form` | Form container (`Form.Field`/`Form.Input`/`Form.Textarea`/`Form.Submit`/`Form.ErrorSummary`) | `action` (a URL or a server action), `method` |
| `FileUpload` | File input with a drop area, previews and checks | `label`, `description`, `maxSize`, `maxFiles`, `onFilesChange`, `onReject`, `progress`, `texts` |
| `NumberField` | Number input with step buttons and locale formatting | `value`, `defaultValue`, `min`, `max`, `step`, `locale`, `formatOptions`, `label`, `onValueChange`, `decreaseLabel`, `increaseLabel` |
| `OTPField` | One-time-password input (other attributes go on the group) | `length`, `value`, `name`, `onValueChange`, `disabled`, `label`, `autoFocus`, `onComplete` |
| `PasswordToggleField` | Password input with visibility toggle | `showToggle` |
| `Toggle` / `ToggleGroup` | Toggle button(s) | Toggle: `variant`, `size`, `label`, `id`, `class`, `className`; ToggleGroup: `defaultValue`, `label`, `class`, `className` |
| `CopyButton` | Copies text and says "Copied" for two seconds (takes only these props) | `value`, `label`, `copiedLabel`, `iconOnly`, `variant`, `size`, `disabled`, `onCopy`, `id`, `class`, `className` |

## Overlays & navigation

| Component | Description | Props |
|-----------|-------------|-------|
| `Accordion` | Collapsible sections | `defaultValue`, `label`, `class`, `className` |
| `Collapsible` | Collapsible container | `defaultValue`, `label`, `class`, `className` |
| `Dialog` | Modal dialog | `label`, `defaultValue`, `defaultOpen`, `open`, `onOpenChange`, `id`, `class`, `className` |
| `AlertDialog` | Confirmation dialog | `label`, `defaultValue`, `defaultOpen`, `open`, `onOpenChange`, `id`, `class`, `className` |
| `Popover` | Floating popover | `label`, `defaultValue`, `defaultOpen`, `open`, `onOpenChange`, `id`, `class`, `className` |
| `Sheet` | Edge-anchored dialog/drawer (`Sheet.Trigger`/`Sheet.Content`/`Sheet.Close`/`Sheet.Title`/`Sheet.Description`) | `label`, `defaultValue`, `defaultOpen`, `open`, `onOpenChange`, `id`, `class`, `className` |
| `Command` | Filterable command list | `items`, `placeholder`, `emptyText`, `label`, `grouped`, `autoFocus`, `class`, `id`, `onSelect` |
| `CommandDialog` | Command palette in a modal, opened with Ctrl+K or Cmd+K | `items`, `onSelect`, `placeholder`, `emptyText`, `label`, `shortcut`, `open`, `onOpenChange`, `children`, `class`, `id` |
| `HoverCard` | Card revealed on hover | `id`, `class`, `className` |
| `DropdownMenu` | Menu triggered by a button | `label`, `defaultValue`, `defaultOpen`, `open`, `onOpenChange`, `id`, `class`, `className` |
| `ContextMenu` | Right-click menu | `class`, `className` |
| `MenuBar` | Horizontal menu bar | `label`, `class`, `className` |
| `NavigationMenu` | Navigation menu | `label`, `class`, `className` |
| `Sidebar` | App sidebar (`Sidebar.Layout`/`Header`/`Content`/`Group`/`Item`/`Footer`/`Trigger`/`Inset`) | Layout: `defaultOpen`, `storageKey`, `sidebarId`, `nonce`; Sidebar: `collapsible` (`icon`, `offcanvas`); Group: `label`, `collapsible`, `defaultOpen`; Item: `href`, `icon`, `badge`, `exact` |
| `Tooltip` | Hover tooltip | `id`, `class`, `className` |
| `Toast` | Toast notifications | `variant` |

## Feedback & display

| Component | Description | Props |
|-----------|-------------|-------|
| `Progress` | Progress indicator | `value`, `max`, `label`, `class`, `className`, `id` |
| `Avatar` | Avatar image/fallback | `src`, `alt`, `fallback`, `size`, `class`, `className`, `id` |
| `Separator` | Horizontal/vertical divider | `orientation`, `decorative`, `style`, `class`, `className`, `id` |
| `AspectRatio` | Fixed aspect-ratio box | `ratio`, `class`, `className`, `id` |
| `ScrollArea` | Styled scroll container | `orientation`, `maxHeight`, `label`, `class`, `className`, `id` |
| `VirtualList` | Scrolling list for thousands of rows | `items`, `itemKey`, `children`, `label`, `height`, `estimateHeight`, `overscan`, `onReady` |
| `VisuallyHidden` | Accessible hidden content | `class`, `className`, `id` |
| `Toolbar` | Toolbar of controls | `label`, `class`, `className` |
| `ThemeToggle` | Light, dark or system theme | `variant` (`segmented`, `button`), `label`, `labels`, `storageKey`, `defaultTheme`, `nonce` |
| `EmptyState` | What a list shows when it has nothing: icon, title, text and an action | `icon`, `title`, `description`, `action`, `id`, `class`, `className` |

## Zero-JS compound components

The interactive components use Krate's compiler-erased CSS signals and a
namespaced part API, so they ship **no page JavaScript bundle**. Compose them
with dotted parts and literal `value`s:

```tsx
<Accordion defaultValue="q1">
  <Accordion.Item>
    <Accordion.Trigger value="q1">Question</Accordion.Trigger>
    <Accordion.Content value="q1">Answer</Accordion.Content>
  </Accordion.Item>
</Accordion>
```

This applies to `Tabs`, `Accordion`/`AccordionMultiple`, `Collapsible`,
`ToggleGroup`/`ToggleGroupMultiple`, `DropdownMenu`, `MenuBar`,
`NavigationMenu`, `Popover`, `Dialog`, `AlertDialog` and `Sheet`. See
[CSS Scopes](/docs/core-concepts/css-signals/) for the model.

`Switch`, `Checkbox`, `RadioGroup`, `Progress`, and `NativeSelect` are built on
native elements or pure CSS. Uncontrolled Toggle and Toast use small delegated
click handlers. Toolbar hydrates for roving focus. `Select`, `ContextMenu`, `Command`, `OTPField`,
`PasswordToggleField`, `Pagination`, `Tooltip`, and `HoverCard` use runtime
signals or event handlers and hydrate on the page (the tooltip and the hover card
need them for Escape dismissal).

Every compound component is used **namespaced** - `Breadcrumb.List`,
`Table.Row`, `Steps.Step`, `Form.Field`, `FileTree.Folder`, `Tabs.Trigger`,
`Dialog.Content`, `Toolbar.Button`, and so on. The flat exports
(`BreadcrumbList`, `TableRow`, ...) still work as deprecated aliases.

An instance's `value`s must be literals. Each instance on a page gets its own
option set, so two `Dialog`s can use different content `value`s.

A trigger and a content may leave `value` off. Those without a value are paired
with each other, so `<Dialog.Trigger>` and `<Dialog.Content>` with no values open
each other (the same goes for `Sheet`, `Popover` and `DropdownMenu`). A trigger
that no content can answer, because every content in the widget has a value and
the trigger does not (or the other way round), is reported as `KR8351` rather
than silently never opening.

Parts generated by mapping over an array that is known at build time work like
parts written out by hand. For options known only at runtime, use the native
`<Select options={...}/>` component rather than a scope component; a part whose
`value` cannot be read at build time is reported as `KR8820`.

## Accessibility and keyboard

Overlay and disclosure components work with a pointer through CSS alone. Pages
that use one also inline a small keyboard and ARIA enhancer (2 to 8 KB, with the parts they use), so the
same components are fully keyboard operable:

| Component | Keyboard | ARIA |
|-----------|----------|------|
| `Dialog`, `AlertDialog`, `Sheet` | Enter/Space on the trigger opens and moves focus into the dialog; Tab and Shift+Tab stay inside; Escape or `Close` closes and returns focus to the trigger | trigger: `role=button`, `aria-haspopup=dialog`, `aria-expanded`, `aria-controls`; panel: `role=dialog` (`alertdialog` for `AlertDialog`), `aria-modal`, `aria-labelledby` from `*.Title`, `aria-describedby` from `*.Description` (or `label`) |
| `Popover` | Enter/Space opens and moves focus in; Escape closes and restores focus | as above, non-modal |
| `DropdownMenu` | Enter/Space/ArrowDown opens and focuses the first item; Up/Down/Home/End move; Escape or activating an item closes and restores focus | trigger `aria-haspopup=menu`; panel `role=menu`; items `role=menuitem` |
| `MenuBar` | as `DropdownMenu`, plus Left/Right between menus | as `DropdownMenu` |
| `NavigationMenu`, `Accordion`, `Collapsible` | Enter/Space toggles and keeps focus | trigger `role=button`, `aria-expanded`, `aria-controls` |
| `Tabs` | Roving tabindex; Left/Right/Home/End select | `role=tablist` > `role=tab` with `aria-selected` |
| `RadioGroup` | One tab stop; the arrow keys move and choose (native radios) | group `role=radiogroup`, named by `label`; `aria-required` with `required` |
| `Switch`, `Checkbox` | Space toggles (a native checkbox) | `role=switch` on the Switch input, named by `label`; both submit under `name`/`value` |
| `Select` | Enter, Space or the arrows on the button open it and focus the search field; Up/Down/Home/End move the active option, Enter chooses, Escape closes and returns to the button, Tab closes | button `role=combobox`; search field `role=combobox` with `aria-activedescendant`; options `role=option` |
| `MultiSelect` | Typing or Up/Down open the list; Up/Down move, Enter adds or removes, Escape closes, Tab leaves. Backspace in an empty field removes the last tag; Left at the start of the field moves to the tags, where Left/Right/Home/End move and Delete, Backspace, Enter or Space remove | field `role=combobox` with `aria-activedescendant`; list `role=listbox` with `aria-multiselectable`; tags are a named list; changes are announced |
| `NumberField` | Up/Down one step, Page Up/Page Down ten, Home/End to `min`/`max`; Enter settles the value and submits the form | `role=spinbutton` with `aria-valuenow`, `aria-valuetext`, `aria-valuemin`, `aria-valuemax` |
| `Command` | Up/Down/Home/End move the active option (kept in view), Enter chooses (ignored while an IME is composing) | input `role=combobox`, `aria-expanded` follows the results, `aria-activedescendant` |
| `ContextMenu` | The trigger is focusable; the ContextMenu key or Shift+F10 opens the menu on its first item; Up/Down/Home/End move, Enter/Space choose, Escape closes and returns to the trigger | panel `role=menu`; items `role=menuitem`, `aria-disabled` for disabled ones |
| `Tooltip`, `HoverCard` | Shown on focus and hover; Escape hides them; the pointer can move onto the tip. `asChild` on the trigger describes a real button or link without a second tab stop | trigger `aria-describedby` the content (`role=tooltip`; `role=group` for the card) |
| `OTPField` | Typing moves to the next box; Backspace on an empty box clears the previous digit; arrows, Home and End move; paste and one-time-code autofill fill all boxes | group labelled by `label`; first box `autocomplete=one-time-code` |

The hidden controller inputs are `aria-hidden` and out of the tab order, so
nothing unnamed is announced. With JavaScript disabled, mouse and touch still
work; keyboard operation needs the enhancer.

`OTPField` names each digit ("Verification code digit 1 of 6"; set `label` to
change the prefix) and `Command` names its input and list (`label`).

### Contrast

The default `--krate-primary` is `#c2410c`, which keeps white text on every
primary `Button`, `Badge`, `LinkButton`, and active `Pagination` page at 4.5:1 or
better (AA). `--krate-primary-text` is the same hue as readable *text* on the
page background (lighter in dark mode), and `--krate-danger-text`,
`--krate-success-text`, and `--krate-warning-text` do the same for status text.
See [Theming Components](/docs/guides/theming/).

### Right-to-left

Component CSS uses logical properties (`margin-inline-start`,
`inset-inline-end`, `border-inline-start`, `text-align: start`), so setting
`dir="rtl"` on `<html>` mirrors `Steps`, `LinkCard`, `Label`,
`PasswordToggleField`, `Table`, `Switch`, `Tooltip`, `HoverCard`, and `Popover`.

A modal `Dialog`, `AlertDialog` or `Sheet` also dims the page behind it, makes it
`inert`, locks page scrolling and, for `Dialog` and `Sheet`, closes when the
backdrop is clicked. Set `--krate-backdrop` to change the colour.

`Form.Field` links its `description` and `error` to the control inside with
`aria-describedby` and sets `aria-invalid` when there is an error; give two fields
with the same label different `id`s. `Card` renders its title as a heading (`h3`;
`titleAs` changes the level), and `ScrollArea` is a named region.

## Props every component takes

Every component accepts `class` (with `className` as an alias) for extra classes on
its root element, and form-like ones accept `id`.

### Native attributes

`Input`, `Textarea`, `Button`, `Label`, `Checkbox`, `Switch`, `RadioGroup.Item`,
`Slider`, `NativeSelect`, `PasswordToggleField`, `Form`, `Form.Input`,
`Form.Textarea` and `Form.Submit` pass every attribute and event of their element
on to it: `min`, `pattern`, `autoFocus`, `aria-*`, `data-*`, `onBlur`, `ref` and the
rest. Attributes work in the React spelling (`maxLength`, `readOnly`) and the HTML
one (`maxlength`, `readonly`).

```tsx
<Input
  type="number"
  name="seats"
  min={1}
  max={50}
  inputMode="numeric"
  aria-describedby="seats-hint"
  data-testid="seats"
  onBlur={() => save()}
/>
```

`Checkbox`, `Switch` and `RadioGroup.Item` put them on the input, so `name`, `value`,
`checked`, `onChange` and `id` behave as on a native one and pair with
`<Label htmlFor>`; `class` and the children belong to the label around it.
`Select` puts them on the button that opens the list. It reports a choice through
`onValueChange(value)`, and its hidden input sends native `input` and `change`
events, which a listener on the form sees.

A page stays free of JavaScript until you pass an event handler, a `ref` or a value
that changes. A form that posts to a server route needs none of them:

```tsx
<Form action="/api/order" method="post">
  <RadioGroup name="plan" label="Plan" defaultValue="free" required>
    <RadioGroup.Item value="free">Free</RadioGroup.Item>
    <RadioGroup.Item value="pro">Pro</RadioGroup.Item>
  </RadioGroup>
  <NativeSelect name="country" label="Country">
    <option value="de">Germany</option>
    <option value="nl">Netherlands</option>
  </NativeSelect>
  <Form.Submit>Order</Form.Submit>
</Form>
```

### Loading buttons

`loading` puts a spinner over the label and makes the button ignore clicks and
submits, Enter in a field included. The button keeps its size, its focus and its
accessible name, and is marked `aria-busy` and `aria-disabled`.

```tsx
const [saving, setSaving] = createSignal(false);

<Form onSubmit={async (e) => {
  e.preventDefault();
  setSaving(true);
  await save(new FormData(e.currentTarget));
  setSaving(false);
}}>
  <Form.Input name="title" />
  <Form.Submit loading={saving()}>Save</Form.Submit>
</Form>
```

It guards the button, not your server: a form can still be sent twice by other
means, so keep the handler safe to repeat.

### Growing and counting textareas

```tsx
<Textarea name="bio" autoGrow rows={2} maxRows={8} showCount maxLength={280} />
```

`autoGrow` fits the field to its text, from `rows` up to `maxRows`. CSS does it
(`field-sizing: content`) where the browser can, a script elsewhere; without either
the field scrolls. `showCount` shows the number of characters, out of `maxLength`
when it is set. Screen readers get the limit with the field and the room left after
a pause in typing; `countText={(left, max) => ...}` translates that sentence. Either
prop hydrates that textarea. A plain `Textarea` stays static.

### Form error summary

`Form.ErrorSummary` lists what is wrong at the top of a form. Each entry is a link
that moves to its field, and the summary takes the focus after a failed submit, so
keyboard and screen reader users start where the problems are.

```tsx
const [state, action] = useActionState(signUp, { errors: null });

<Form action={action} method="post">
  <Form.ErrorSummary errors={state.errors} />
  <Form.Field label="Email" error={state.errors?.email}>
    <Form.Input id="email" name="email" type="email" required />
  </Form.Field>
  <Form.Submit>Sign up</Form.Submit>
</Form>
```

`errors` is a list of `{ field, message }` or an object with a message, or several,
per field. `field` is the field's `id` or `name`. Give fields an `id` equal to their
name and the links work without JavaScript as well.

It also shows what the browser itself finds (`required`, `type="email"`, `pattern`)
in place of the bubble on the first field, and marks those fields `aria-invalid`
until they are right. `native={false}` leaves that to the browser. `title` changes
the heading.

### File upload

```tsx
<Form action="/api/files" method="post" enctype="multipart/form-data">
  <FileUpload
    name="photos"
    multiple
    accept="image/*"
    maxSize={5 * 1024 * 1024}
    maxFiles={4}
    description="Up to 4 images of 5 MB"
  />
  <Form.Submit>Upload</Form.Submit>
</Form>
```

A native file input covers the drop area, so choosing, dropping and posting the form
work before the script loads and without it. With it, a second choice adds to the
first, each file has a preview and a remove button, and files that break `accept`,
`maxSize` or `maxFiles` are left out with a message. The input always holds exactly
the files on the list, so a plain form post sends those. These checks help the
visitor; check type and size on the server too.

To upload yourself, take the files from `onFilesChange(files)` and show how far they
are with `progress`. It returns a percentage for a bar, or anything else to show:

```tsx
<FileUpload multiple onFilesChange={setFiles} progress={(file) => done()[file.name]} />
```

`onReject(rejected)` gets the files that were left out with a `reason` (`type`,
`size` or `count`), and `texts` translates the texts.

### Multi-select

```tsx
<Label htmlFor="tags">Tags</Label>
<MultiSelect
  id="tags"
  name="tags"
  options={[{ value: 'ui', label: 'UI' }, { value: 'api', label: 'API' }]}
  defaultValue={['ui']}
  max={5}
  required
  onValueChange={(values) => setTags(values)}
/>
```

Each chosen value is posted as its own `tags` entry, so the server reads them with
`formData.getAll('tags')`. `max` limits the number, `required` asks for at least one,
and `texts` translates what is shown and announced. Choosing needs JavaScript; for a
form that must work without it, use checkboxes.

### Number field

```tsx
<NumberField
  name="price"
  label="Price"
  defaultValue={1234.5}
  min={0}
  step={0.5}
  locale="de-DE"
  formatOptions={{ style: 'currency', currency: 'EUR' }}
/>
```

The field shows `1.234,50 €` and reads what is typed in the same way; the form gets
the plain `1234.5`. A value outside `min` and `max` moves to the nearest limit when
the field is left, and text that is no number gives way to the last value. The
language is the page's `lang` unless `locale` is set. Steps count from `min`, and
holding a button repeats. Until the script runs, and without it, it is a native
number input.

## Controlling overlays

`Dialog`, `AlertDialog`, `Sheet`, `Popover`, and `DropdownMenu` accept:

| Prop | Meaning |
|------|---------|
| `defaultOpen` | Open the first content on load (a literal, no JS) |
| `defaultValue` | Open the content with this literal `value` on load (no JS) |
| `open` | Controlled state; `true` opens the first content, `false` closes it |
| `onOpenChange` | Called with `true`/`false` whenever the overlay opens or closes |
| `id` | Element id, a handle for the functions below |

Passing `open` or `onOpenChange` hydrates a small bridge for that overlay only;
overlays that use neither stay free of page JS.

```tsx
const [open, setOpen] = createSignal(false);

<Dialog open={open()} onOpenChange={setOpen}>
  <Dialog.Content value="c">
    <Dialog.Title>Edit profile</Dialog.Title>
    <Dialog.Close>Close</Dialog.Close>
  </Dialog.Content>
</Dialog>
```

From any client code, `openOverlay('#id', value?)`, `closeOverlay('#id')`,
`setOverlayOpen('#id', open)`, `isOverlayOpen('#id')`, and
`onOverlayChange('#id', cb)` drive an overlay that has an `id` (or any element
inside it). They return `false` when the target is not an overlay.

### Toasts

`<Toast>` renders a toast in the page. For notifications from event handlers,
call `toast()`; it shows them in the bottom corner with the same styles:

```tsx
import { toast } from '@krate/components';

toast({ title: 'Saved', description: 'Your changes were saved.', variant: 'success' });
```

| Option | Meaning |
|--------|---------|
| `title`, `description` | The text |
| `variant` | `default`, `success`, `destructive` or `loading` (a spinner) |
| `duration` | Milliseconds until it closes itself; `0` keeps it. Default 5000, 10000 with an `action`, and `loading` stays |
| `action` | `{ label, onClick }`, a button such as Undo. The toast closes after it unless the handler calls `event.preventDefault()` |
| `id` | Reuse the id of a toast to change it in place |
| `onDismiss` | Runs once when the toast goes away |

```tsx
toast({
  title: 'Message deleted',
  action: { label: 'Undo', onClick: () => restore(id) },
});
```

`toast()` returns `{ id, update, dismiss }`. `toast.promise()` shows a loading toast
that becomes the success or error one, and returns the promise:

```tsx
const file = await toast.promise(upload(data), {
  loading: 'Uploading',
  success: (file) => `${file.name} uploaded`,
  error: (e) => ({ title: 'Upload failed', description: String(e) }),
});
```

Three toasts show at once and the rest wait for a place.
`toast.configure({ limit, label, closeLabel })` changes the number and the texts
for screen readers; `toast.dismiss(id?)` closes one toast or all.

The time stops while the pointer or the focus is in the toasts and while the tab is
hidden. Screen readers hear a toast politely, a `destructive` one at once. F8 moves
the focus to the toasts, Escape closes the focused one, and the focus then goes
back to where it was. Do not put something in a toast that cannot be reached
elsewhere: it goes away.

`toast()` is client-only; calling it during server rendering throws. It needs no
`<Toast>` or other host on the page: it creates its own region and ships the toast
styles itself, so importing `toast` is enough.

### confirm()

Asks a yes or no question from an event handler, with the look of `AlertDialog` and
no component on the page:

```tsx
import { confirm } from '@krate/components';

if (await confirm('Discard the draft?')) discard();

const ok = await confirm({
  title: 'Delete the project?',
  description: 'This cannot be undone.',
  confirmLabel: 'Delete',
  destructive: true,
});
```

`cancelLabel` names the other button. Cancel, Escape and the back button answer
`false`; a click outside does nothing, as for any alert dialog. The focus starts on
the confirm button, or on Cancel when the question is `destructive`, stays inside,
and returns to the element that had it. It is a native modal `<dialog>`, so it also
works on top of an open `Dialog` or `Sheet`. Like `toast()` it is client-only.

## Theme toggle

```tsx
<ThemeToggle />
<ThemeToggle variant="button" />
```

`segmented` shows light, dark and system side by side as a radio group; `button` is
one button that goes to the next. The choice is kept in `localStorage`, and other
tabs and the system setting are followed while the page is open.

The component adds a small inline script to the `<head>` that sets two attributes
on `<html>` before the first paint, so there is no flash of the other theme:

- `data-theme` is `light` or `dark`, never `system`. The component tokens follow it;
  so can your CSS and a Tailwind `dark` variant.
- `data-theme-choice` is `light`, `dark` or `system`.

Render `<ThemeScript />` on pages that have no toggle but should follow the choice,
with the same `storageKey` and `defaultTheme`. From code, `getTheme()` and
`setTheme('dark')` read and change it.

**Content-Security-Policy.** Pass `nonce` when pages are rendered per request. On a
static site the script text is the same for the same options, so allow it by hash:
`themeScript({ storageKey, defaultTheme })` returns the text to hash. When a policy
blocks the script, or without JavaScript, the page follows the system setting and
the toggle is hidden.

## App sidebar

```tsx
<Sidebar.Layout>
  <Sidebar>
    <Sidebar.Header>Acme</Sidebar.Header>
    <Sidebar.Content>
      <Sidebar.Group label="Shop">
        <Sidebar.Item href="/" icon={<Icon name="lucide:home" />}>Overview</Sidebar.Item>
        <Sidebar.Item href="/orders" icon={<Icon name="lucide:box" />} badge={3}>Orders</Sidebar.Item>
      </Sidebar.Group>
      <Sidebar.Group label="Settings" collapsible>
        <Sidebar.Item href="/settings/team">Team</Sidebar.Item>
      </Sidebar.Group>
    </Sidebar.Content>
    <Sidebar.Footer>{/* the signed-in user */}</Sidebar.Footer>
  </Sidebar>
  <Sidebar.Inset>
    <header><Sidebar.Trigger /></header>
    <main>{props.children}</main>
  </Sidebar.Inset>
</Sidebar.Layout>
```

From 768px wide the sidebar sits beside the page. `Sidebar.Trigger`, or Ctrl+B and
Cmd+B, shrinks it to its icons (`collapsible="offcanvas"` hides it instead). The
state is remembered and applied before the first paint; pass `nonce` to the layout
when your Content-Security-Policy needs one. Below 768px it is a drawer: a native
popover that opens, closes on Escape and closes on a tap outside without
JavaScript, and closes when you navigate.

The router marks the item of the current page with `aria-current="page"`. An item is
highlighted on the pages below it too (`/orders/7` for `/orders`); `exact` turns that
off. An item without `href` is a button. Text that is out of sight in the icon state
stays in the accessible name and shows as a tooltip. The parts of the sidebar with
the class `krate-sidebar-text` are the ones hidden then, so put it on your own text
in the header and footer.

Set `--krate-sidebar-width` (256px) and `--krate-sidebar-icon-width` (56px) on
`.krate-sidebar-layout` to change the sizes. `Sidebar.Inset` is a plain element: bring
your own `<main>`.

## Command palette

```tsx
<CommandDialog
  items={[
    { value: 'home', label: 'Overview', group: 'Pages', href: '/' },
    { value: 'orders', label: 'Orders', group: 'Pages', href: '/orders', keywords: 'sales' },
    { value: 'theme', label: 'Switch theme', group: 'Actions' },
  ]}
  onSelect={(value) => run(value)}
>
  Search
</CommandDialog>
```

The children become a button that opens it; without them Ctrl+K and Cmd+K do, or
`open`. `shortcut` changes the key, `shortcut=""` turns it off. Items with an `href`
are links: Enter and a click navigate inside the site without a page load, and with
Ctrl or Cmd they open a new tab. `onSelect` runs for them too. Up, Down, Home and
End move, typing filters, Escape
closes, and the focus goes back to where it was. The palette does not open on top of
another modal.

`Command` alone is the same list in the page; `grouped` gives it the headings.

## Virtual list

```tsx
<VirtualList items={orders()} itemKey={(o) => o.id} label="Orders" height={480} estimateHeight={56}>
  {(order) => <OrderRow order={order} />}
</VirtualList>
```

Only the rows in view are in the page, plus `overscan` (6) on each side. Rows may
differ in height: `estimateHeight` stands in until a row has been measured, and what
is in view stays in place while the rows above it are. When `items` changes, rows
keep their state and height by `itemKey`. `onReady({ scrollToIndex })` gives a function
that scrolls to a row, with `start`, `center` or `end`.

The list is a tab stop that scrolls with the arrow keys, Page Up, Page Down, Home and
End. It is a named list whose rows say their place in the whole (`aria-posinset`,
`aria-setsize`), and a row with the focus stays in the page when it scrolls out of
view. The first rows are in the server's HTML.

What is not in the page cannot be found, so know the limits before you use it:

- Find in page, printing and search engines see only the rows in view. Offer a search
  of your own next to the list.
- A screen reader's list of links or headings holds only those rows. Moving through
  the list row by row works, as new rows come in while it scrolls.
- Text selection ends at the edge of the rendered rows.

Up to a thousand rows or so, plain rows with this CSS render quickly too and have none
of these limits:

```css
.row {
  content-visibility: auto;
  contain-intrinsic-size: auto 56px;
}
```

## Empty state

```tsx
<EmptyState
  icon="lucide:inbox"
  title="No messages"
  description="New messages show up here."
  action={<LinkButton href="/new">Write one</LinkButton>}
/>
```

## Copy button

`<CopyButton value="npm install" />` copies `value` and shows "Copied", which
screen readers announce too. With `iconOnly` the `label` becomes the accessible
name. It also works on plain `http` pages, where browsers have no clipboard API.

## Not yet included

These larger components are planned and not part of the library yet: Combobox,
DatePicker/Calendar, DataTable, Carousel.
