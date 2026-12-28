import { describe, expect, it } from 'vitest';
import * as primitives from '../src';
import { Slot } from '../src/slot/slot';

const components = [
  'Accordion', 'AlertDialog', 'AspectRatio', 'Avatar', 'Checkbox', 'Collapsible',
  'ContextMenu', 'Dialog', 'DropdownMenu', 'Form', 'HoverCard', 'Label', 'Menubar',
  'NavigationMenu', 'OneTimePasswordField', 'PasswordToggleField', 'Popover',
  'Progress', 'RadioGroup', 'ScrollArea', 'Select', 'Separator', 'Slider', 'Switch',
  'Tabs', 'Toast', 'Toggle', 'ToggleGroup', 'Toolbar', 'Tooltip',
  'AccessibleIcon', 'DirectionProvider', 'DismissableLayer', 'Portal', 'Slot', 'VisuallyHidden',
] as const;

describe('primitive entry points', () => {
  it.each(components)('%s has the same root and subpath export', async (name) => {
    const path = name.replace(/[A-Z]/g, (letter) => '-' + letter.toLowerCase()).slice(1);
    const entry = await import(/* @vite-ignore */ '@krate/primitives/' + path);
    expect(primitives[name]).toBeTypeOf('function');
    expect(entry[name]).toBe(primitives[name]);
  });

  it('keeps form submission and accessible names without a theme', () => {
    const form = document.createElement('form');
    form.append(primitives.Switch({ name: 'alerts', label: 'Alerts', value: 'yes' }) as unknown as Node);
    const input = form.querySelector('input')!;
    expect(input.getAttribute('role')).toBe('switch');
    expect(input.labels![0].textContent).toBe('Alerts');
    expect(new FormData(form).has('alerts')).toBe(false);
    input.click();
    expect(new FormData(form).get('alerts')).toBe('yes');
  });

  it('names an icon once and inherits direction from the DOM', () => {
    const icon = primitives.AccessibleIcon({ label: 'Save', children: 'disk' });
    const root = primitives.DirectionProvider({ dir: 'rtl', children: icon }) as unknown as HTMLElement;
    expect(root.dir).toBe('rtl');
    expect(root.querySelector('[role=img]')?.getAttribute('aria-label')).toBe('Save');
    expect(root.querySelector('[aria-hidden=true]')?.textContent).toBe('disk');
  });

  it('merges attributes on the single child of a slot', () => {
    const child = <button class="child">Save</button>;
    const el = Slot({ children: child, class: 'parent', title: 'Save' }) as unknown as HTMLElement;
    expect(el.tagName).toBe('BUTTON');
    expect(el.classList.contains('child')).toBe(true);
    expect(el.classList.contains('parent')).toBe(true);
    expect(el.title).toBe('Save');
  });
});
