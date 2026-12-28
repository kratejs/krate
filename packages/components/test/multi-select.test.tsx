import { describe, expect, it } from 'vitest';
import { MultiSelect } from '../src/multi-select/multi-select';

const options = [{ value: 'a', label: 'Apple' }, { value: 'b', label: 'Pear', disabled: true }, { value: 'c' }];
const render = (props = {}) => MultiSelect({ options, ...props }) as unknown as HTMLElement;

describe('MultiSelect', () => {
  it('posts one entry per value and names the remove buttons', () => {
    const el = render({ name: 'fruit', defaultValue: ['a', 'c'] });
    expect(Array.from(el.querySelectorAll<HTMLInputElement>('input[type=hidden]'), (i) => [i.name, i.value])).toEqual([['fruit', 'a'], ['fruit', 'c']]);
    expect(Array.from(el.querySelectorAll('li button'), (b) => b.getAttribute('aria-label'))).toEqual(['Remove Apple', 'Remove c']);
  });

  it('is a combobox that controls a multi-selectable listbox', () => {
    const el = render({ id: 'fruit', label: 'Fruit', defaultValue: ['a'], required: true });
    const input = el.querySelector<HTMLInputElement>('[role=combobox]')!;
    const list = el.querySelector('[role=listbox]')!;
    expect([input.id, input.getAttribute('aria-label'), input.getAttribute('aria-expanded'), input.required]).toEqual(['fruit', 'Fruit', 'false', false]);
    expect(input.getAttribute('aria-controls')).toBe(list.id);
    expect(list.getAttribute('aria-multiselectable')).toBe('true');
    expect(Array.from(list.children, (o) => [o.getAttribute('aria-selected'), o.getAttribute('aria-disabled')])).toEqual([['true', null], ['false', 'true'], ['false', null]]);
    expect(render({ required: true }).querySelector<HTMLInputElement>('[role=combobox]')!.required).toBe(true);
  });
});
