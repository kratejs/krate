import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  Accordion,
  AlertDialog,
  Avatar,
  Checkbox,
  Collapsible,
  ContextMenu,
  Dialog,
  DismissableLayer,
  DismissableLayerBranch,
  DropdownMenu,
  FocusGuards,
  Form,
  HoverCard,
  Menubar,
  NavigationMenu,
  OneTimePasswordField,
  PasswordToggleField,
  Popover,
  Primitive,
  Progress,
  RadioGroup,
  ScrollArea,
  Select,
  Slider,
  Slot,
  Slottable,
  Switch,
  Tabs,
  Toast,
  ToggleGroup,
  Toolbar,
  Tooltip,
  computePosition,
  createCollection,
  createControllableState,
  createTypeahead,
  registerBranch,
  registerLayer,
} from '../src';

function unwrap(node: unknown): HTMLElement {
  const el = node as HTMLElement;
  if (el && el.tagName === 'DIV' && el.style.display === 'contents' && el.firstElementChild) {
    return el.firstElementChild as HTMLElement;
  }
  return el;
}

afterEach(() => {
  document.body.replaceChildren();
});

describe('Phase 1: Foundations', () => {
  it('merges Slot props onto Slottable child while keeping sibling nodes', () => {
    const el = Slot({
      class: 'btn-base',
      'data-slot': 'yes',
      children: [
        <span class="before">L</span>,
        Slottable({ children: <a href="/docs" class="link">Docs</a> }),
        <span class="after">R</span>,
      ],
    }) as unknown as HTMLElement;
    expect(el.tagName).toBe('A');
    expect(el.getAttribute('href')).toBe('/docs');
    expect(el.classList.contains('btn-base')).toBe(true);
    expect(el.classList.contains('link')).toBe(true);
    expect(el.getAttribute('data-slot')).toBe('yes');
    expect(el.firstElementChild?.className).toBe('before');
    expect(el.lastElementChild?.className).toBe('after');
    expect(el.textContent).toBe('LDocsR');
  });

  it('supports polymorphic Primitive.<tag> and asChild', () => {
    const btn = Primitive.button({ type: 'button', class: 'p-btn', children: 'Go' }) as unknown as HTMLElement;
    expect(btn.tagName).toBe('BUTTON');
    expect(btn.textContent).toBe('Go');

    const slotted = Primitive.div({ asChild: true, class: 'wrapped', children: <section id="s1">Hi</section> }) as unknown as HTMLElement;
    expect(slotted.tagName).toBe('SECTION');
    expect(slotted.id).toBe('s1');
    expect(slotted.classList.contains('wrapped')).toBe(true);
  });

  it('orders dynamic items by DOM position in createCollection', () => {
    const col = createCollection<{ value: string }>();
    const container = document.createElement('div');
    const a = document.createElement('button');
    const b = document.createElement('button');
    const c = document.createElement('button');
    container.append(a, b, c);
    document.body.append(container);
    col.register(c, { value: 'c' });
    col.register(a, { value: 'a' });
    col.register(b, { value: 'b' });
    expect(col.getItems(container).map((i) => i.value)).toEqual(['a', 'b', 'c']);
  });

  it('treats DismissableLayerBranch as inside the active layer', () => {
    const layer = document.createElement('div');
    const branch = document.createElement('div');
    document.body.append(layer, branch);
    const onDismiss = vi.fn();
    const unregLayer = registerLayer(layer, { onDismiss });
    const unregBranch = registerBranch(branch);
    try {
      branch.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true }));
      expect(onDismiss).not.toHaveBeenCalled();
      document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true }));
      expect(onDismiss).toHaveBeenCalledOnce();
    } finally {
      unregBranch();
      unregLayer();
    }
    expect(DismissableLayer.Branch).toBe(DismissableLayerBranch);
    expect(typeof FocusGuards).toBe('function');
  });

  it('manages controlled and uncontrolled values via createControllableState', () => {
    const onChange = vi.fn();
    const [val, setVal] = createControllableState(() => undefined as string | undefined, 'a', onChange);
    expect(val()).toBe('a');
    setVal('b');
    expect(val()).toBe('b');
    expect(onChange).toHaveBeenCalledWith('b');

    const onChange2 = vi.fn();
    const [cVal, setCVal] = createControllableState(() => 'fixed', 'init', onChange2);
    expect(cVal()).toBe('fixed');
    setCVal('next');
    expect(cVal()).toBe('fixed');
    expect(onChange2).toHaveBeenCalledWith('next');
  });

  it('matches items by prefix in createTypeahead', () => {
    const match = createTypeahead();
    const mk = (text: string) => {
      const el = document.createElement('div');
      el.textContent = text;
      return el;
    };
    const items = [mk('Apple'), mk('Banana'), mk('Blueberry')];
    const hit1 = match(items, items[0], new KeyboardEvent('keydown', { key: 'b' }));
    expect(hit1?.textContent).toBe('Banana');
    const hit2 = match(items, hit1!, new KeyboardEvent('keydown', { key: 'l' }));
    expect(hit2?.textContent).toBe('Blueberry');
  });
});

describe('Phase 2: Overlays, Portals, and Positioning', () => {
  it('exposes Portal, Overlay, Arrow, Anchor, Title, Description parts', () => {
    expect(Dialog.Portal).toBeTypeOf('function');
    expect(Dialog.Overlay).toBeTypeOf('function');
    expect(AlertDialog.Portal).toBeTypeOf('function');
    expect(AlertDialog.Overlay).toBeTypeOf('function');
    expect(Popover.Anchor).toBeTypeOf('function');
    expect(Popover.Portal).toBeTypeOf('function');
    expect(Popover.Arrow).toBeTypeOf('function');
    expect(Popover.Title).toBeTypeOf('function');
    expect(Popover.Description).toBeTypeOf('function');
    expect(Tooltip.Provider).toBeTypeOf('function');
    expect(Tooltip.Portal).toBeTypeOf('function');
    expect(Tooltip.Arrow).toBeTypeOf('function');
    expect(HoverCard.Portal).toBeTypeOf('function');
    expect(HoverCard.Arrow).toBeTypeOf('function');
  });

  it('computes 4-side positioning with per-edge collisionPadding and sticky', () => {
    const bounds = { left: 0, top: 0, right: 400, bottom: 300 };
    const anchor = { left: 320, right: 380, top: 100, bottom: 130 };
    const popup = { width: 120, height: 60 };
    const res = computePosition(anchor, popup, bounds, false, {
      side: 'right',
      align: 'center',
      sideOffset: 8,
      collisionPadding: { left: 10, right: 10, top: 10, bottom: 10 },
    });
    expect(res.side).toBe('left');
    expect(res.x).toBe(320 - 120 - 8);
    expect(res.y).toBe(100 + (30 - 60) * 0.5);
  });

  it('supports controlled Tooltip and HoverCard state', () => {
    const tip = unwrap(
      Tooltip({
        open: true,
        children: [
          <Tooltip.Trigger>Info</Tooltip.Trigger>,
          <Tooltip.Content>Helpful hint</Tooltip.Content>,
        ],
      }),
    );
    expect(tip.querySelector('[role=tooltip]')?.textContent).toBe('Helpful hint');

    const card = unwrap(
      HoverCard({
        open: true,
        children: [
          <HoverCard.Trigger>@krate</HoverCard.Trigger>,
          <HoverCard.Content>Krate framework</HoverCard.Content>,
        ],
      }),
    );
    expect(card.querySelector('[role=group]')?.textContent).toBe('Krate framework');
  });
});

describe('Phase 3: Compound APIs', () => {
  it('exposes the full compound Select API alongside options shorthand', () => {
    expect(Select.Root).toBe(Select);
    expect(Select.Trigger).toBeTypeOf('function');
    expect(Select.Value).toBeTypeOf('function');
    expect(Select.Icon).toBeTypeOf('function');
    expect(Select.Portal).toBeTypeOf('function');
    expect(Select.Content).toBeTypeOf('function');
    expect(Select.Viewport).toBeTypeOf('function');
    expect(Select.Group).toBeTypeOf('function');
    expect(Select.Label).toBeTypeOf('function');
    expect(Select.Item).toBeTypeOf('function');
    expect(Select.ItemText).toBeTypeOf('function');
    expect(Select.ItemIndicator).toBeTypeOf('function');
    expect(Select.Separator).toBeTypeOf('function');
    expect(Select.ScrollUpButton).toBeTypeOf('function');
    expect(Select.ScrollDownButton).toBeTypeOf('function');
    expect(Select.Arrow).toBeTypeOf('function');
  });

  it('exposes compound Slider parts and preserves zero-JS native input shorthand', () => {
    expect(Slider.Root).toBe(Slider);
    expect(Slider.Track).toBeTypeOf('function');
    expect(Slider.Range).toBeTypeOf('function');
    expect(Slider.Thumb).toBeTypeOf('function');

    const input = Slider({ min: 0, max: 50, defaultValue: 10, label: 'Volume' }) as unknown as HTMLInputElement;
    expect(input.tagName).toBe('INPUT');
    expect(input.type).toBe('range');
    expect(input.value).toBe('10');

    const multi = unwrap(Slider({ defaultValue: [20, 80], name: 'price' }));
    expect(multi.querySelectorAll('input[type=hidden][name=price]')).toHaveLength(2);
    expect(multi.querySelectorAll('[role=slider]')).toHaveLength(2);
  });

  it('exposes compound ScrollArea parts and preserves zero-JS shorthand', () => {
    expect(ScrollArea.Viewport).toBeTypeOf('function');
    expect(ScrollArea.Scrollbar).toBeTypeOf('function');
    expect(ScrollArea.Thumb).toBeTypeOf('function');
    expect(ScrollArea.Corner).toBeTypeOf('function');

    const plain = ScrollArea({ orientation: 'horizontal', label: 'Code', children: 'abc' }) as unknown as HTMLElement;
    expect(plain.getAttribute('role')).toBe('region');
    expect(plain.classList.contains('krate-scroll-area-horizontal')).toBe(true);
  });

  it('supports Checkbox indeterminate state and indicator forceMount', () => {
    const el = unwrap(Checkbox({ checked: 'indeterminate', children: 'Select all' }));
    const input = el.querySelector('input')!;
    expect(input.indeterminate).toBe(true);
    expect(input.getAttribute('aria-checked')).toBe('mixed');
    expect(el.getAttribute('data-state')).toBe('indeterminate');
  });

  it('supports Switch state attributes and Switch.Thumb', () => {
    const el = unwrap(Switch({ checked: true, label: 'Dark mode' }));
    expect(el.getAttribute('data-state')).toBe('checked');
    expect(el.querySelector('.krate-switch-thumb')?.getAttribute('data-state')).toBe('checked');
  });

  it('supports RadioGroup orientation and Indicator', () => {
    const el = unwrap(
      RadioGroup({
        orientation: 'horizontal',
        defaultValue: 'a',
        children: [
          <RadioGroup.Item value="a">A</RadioGroup.Item>,
          <RadioGroup.Item value="b">B</RadioGroup.Item>,
        ],
      }),
    );
    expect(el.getAttribute('data-orientation')).toBe('horizontal');
    expect(el.getAttribute('aria-orientation')).toBe('horizontal');
    expect(RadioGroup.Indicator).toBeTypeOf('function');
  });

  it('supports compound Progress.Indicator and getValueLabel', () => {
    const el = unwrap(
      Progress({
        value: 40,
        max: 100,
        getValueLabel: (v, m) => `${v} of ${m}`,
        children: <Progress.Indicator />,
      }),
    );
    expect(el.getAttribute('role')).toBe('progressbar');
    expect(el.getAttribute('aria-valuetext')).toBe('40 of 100');
    expect(el.getAttribute('data-state')).toBe('loading');
    expect(el.getAttribute('data-value')).toBe('40');
    expect(el.querySelector('.krate-progress-indicator')).toBeTruthy();
  });

  it('supports Avatar Image onLoadingStatusChange and Fallback', () => {
    const onLoadingStatusChange = vi.fn();
    const img = Avatar.Image({ src: '/ok.png', alt: 'User', onLoadingStatusChange }) as unknown as HTMLImageElement;
    document.body.append(img);
    img.dispatchEvent(new Event('load'));
    expect(onLoadingStatusChange).toHaveBeenCalledWith('loaded');
    expect(Avatar.Fallback).toBeTypeOf('function');
  });

  it('exposes composable Form parts', () => {
    expect(Form.Root).toBe(Form);
    expect(Form.Field).toBeTypeOf('function');
    expect(Form.Label).toBeTypeOf('function');
    expect(Form.Control).toBeTypeOf('function');
    expect(Form.Message).toBeTypeOf('function');
    expect(Form.ValidityState).toBeTypeOf('function');
    expect(Form.Submit).toBeTypeOf('function');
  });

  it('supports Toast.Provider, Toast.Viewport, Toast.Action, and Toast.Close', () => {
    expect(Toast.Provider).toBeTypeOf('function');
    expect(Toast.Viewport).toBeTypeOf('function');
    expect(Toast.Action).toBeTypeOf('function');
    const action = Toast.Action({ altText: 'Undo delete', children: 'Undo' }) as unknown as HTMLElement;
    expect(action.getAttribute('data-alt-text')).toBe('Undo delete');
  });

  it('exposes Toolbar.ToggleGroup and Toolbar.ToggleItem', () => {
    expect(Toolbar.ToggleGroup).toBeTypeOf('function');
    expect(Toolbar.ToggleItem).toBeTypeOf('function');
  });

  it('supports composable OneTimePasswordField parts', () => {
    const el = unwrap(
      OneTimePasswordField({
        validationType: 'numeric',
        children: [
          <OneTimePasswordField.Input />,
          <OneTimePasswordField.Input />,
          <OneTimePasswordField.HiddenInput name="otp" />,
        ],
      }),
    );
    expect(el.querySelectorAll('.krate-otp-field-input')).toHaveLength(2);
    expect(el.querySelector('input[type=hidden][name=otp]')).toBeTruthy();
  });

  it('exposes composable PasswordToggleField parts and toggles shorthand', () => {
    expect(PasswordToggleField.Input).toBeTypeOf('function');
    expect(PasswordToggleField.Toggle).toBeTypeOf('function');
    expect(PasswordToggleField.Icon).toBeTypeOf('function');
    expect(PasswordToggleField.Slot).toBeTypeOf('function');

    const onVisibilityChange = vi.fn();
    const el = unwrap(PasswordToggleField({ onVisibilityChange }));
    document.body.append(el);
    const btn = el.querySelector('button')!;
    btn.click();
    expect(onVisibilityChange).toHaveBeenCalledWith(true);
  });

  it('exposes Accordion.Header, Collapsible, Tabs, and ToggleGroup Radix parts', () => {
    expect(Accordion.Header).toBeTypeOf('function');
    expect(Collapsible.Content).toBeTypeOf('function');
    expect(Tabs.List).toBeTypeOf('function');
    expect(ToggleGroup.Item).toBeTypeOf('function');
  });
});

describe('Phase 4: Menus, Submenus, and Navigation', () => {
  it('exposes full menu parts on DropdownMenu, Menubar, and ContextMenu', () => {
    for (const Menu of [DropdownMenu, Menubar, ContextMenu]) {
      expect(Menu.Portal).toBeTypeOf('function');
      expect(Menu.Group).toBeTypeOf('function');
      expect(Menu.CheckboxItem).toBeTypeOf('function');
      expect(Menu.RadioGroup).toBeTypeOf('function');
      expect(Menu.RadioItem).toBeTypeOf('function');
      expect(Menu.ItemIndicator).toBeTypeOf('function');
      expect(Menu.Sub).toBeTypeOf('function');
      expect(Menu.SubTrigger).toBeTypeOf('function');
      expect(Menu.SubContent).toBeTypeOf('function');
      expect(Menu.Arrow).toBeTypeOf('function');
    }
    expect(Menubar.Menu).toBeTypeOf('function');
  });

  it('toggles MenuCheckboxItem when connected to the DOM', () => {
    const onCheckedChange = vi.fn();
    const cb = unwrap(
      DropdownMenu.CheckboxItem({
        defaultChecked: false,
        onCheckedChange,
        children: 'Show status bar',
      }),
    );
    document.body.append(cb);
    expect(cb.getAttribute('role')).toBe('menuitemcheckbox');
    expect(cb.getAttribute('aria-checked')).toBe('false');
    cb.click();
    expect(onCheckedChange).toHaveBeenCalledWith(true);
  });

  it('exposes full NavigationMenu compound parts and active link state', () => {
    expect(NavigationMenu.List).toBeTypeOf('function');
    expect(NavigationMenu.Item).toBeTypeOf('function');
    expect(NavigationMenu.Sub).toBeTypeOf('function');
    expect(NavigationMenu.Indicator).toBeTypeOf('function');
    expect(NavigationMenu.Viewport).toBeTypeOf('function');
    const link = NavigationMenu.Link({
      asChild: true,
      active: true,
      children: <a href="/docs">Docs</a>,
    }) as unknown as HTMLElement;
    expect(link.getAttribute('aria-current')).toBe('page');
    expect(link.hasAttribute('data-active')).toBe(true);
  });
});

describe('Compound keyboard and naming regressions', () => {
  it('lets the trigger and viewport supply their own accessible names', () => {
    const trigger = Select.Trigger({ 'aria-label': 'Country' }) as unknown as HTMLElement;
    const viewport = Select.Viewport({ 'aria-label': 'Countries' }) as unknown as HTMLElement;
    expect(trigger.getAttribute('aria-label')).toBe('Country');
    expect(viewport.getAttribute('aria-label')).toBe('Countries');
  });

  it('allows keyboard selection and respects cancelled menu selection', () => {
    const change = vi.fn();
    const item = unwrap(DropdownMenu.CheckboxItem({ onCheckedChange: change }));
    document.body.append(item);
    item.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true, cancelable: true }));
    expect(change).toHaveBeenCalledWith(true);
    const cancelled = unwrap(DropdownMenu.CheckboxItem({
      onCheckedChange: change,
      onSelect: e => e.preventDefault(),
    }));
    document.body.append(cancelled);
    cancelled.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    expect(change).toHaveBeenCalledTimes(1);
  });

  it('preserves the visible password toggle name', () => {
    const button = PasswordToggleField.Toggle({ children: 'Reveal' }) as unknown as HTMLElement;
    expect(button.textContent).toBe('Reveal');
    expect(button.hasAttribute('aria-label')).toBe(false);
  });
});
