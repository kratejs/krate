import { describe, expect, it, vi } from 'vitest';
import { Input } from '../src/input/input';
import { Textarea } from '../src/textarea/textarea';
import { Button } from '../src/button/button';
import { Label } from '../src/label/label';
import { Checkbox } from '../src/checkbox/checkbox';
import { Switch } from '../src/switch/switch';
import { Slider } from '../src/slider/slider';
import { NativeSelect, Select } from '../src/select/select';
import { RadioGroup, RadioGroupItem } from '../src/radio-group/radio-group';
import { OTPField } from '../src/otp-field/otp-field';
import { PasswordToggleField } from '../src/password-toggle-field/password-toggle-field';
import { Form, FormField, FormInput, FormSubmit, FormTextarea } from '../src/form/form';

const show = (node: unknown): HTMLElement => {
  document.body.innerHTML = '';
  document.body.append(node as Node);
  return document.body.firstElementChild as HTMLElement;
};
const attrs = (el: Element) => Object.fromEntries(Array.from(el.attributes, (a) => [a.name.toLowerCase(), a.value]));

describe('native attributes', () => {
  it('Input passes attributes in React and HTML spellings', () => {
    const el = show(<Input type="number" min={1} max={9} step={2} maxLength={4} inputMode="numeric" readonly autocomplete="off" aria-describedby="hint" data-testid="qty" title="Quantity" class="wide" className="tall" />);
    expect(attrs(el)).toMatchObject({
      type: 'number', min: '1', max: '9', step: '2', maxlength: '4', inputmode: 'numeric', readonly: '', autocomplete: 'off',
      'aria-describedby': 'hint', 'data-testid': 'qty', title: 'Quantity', class: 'krate-input wide tall',
    });
    expect(attrs(show(<Input maxlength={7} pattern="[a-z]+" />))).toMatchObject({ type: 'text', maxlength: '7', pattern: '[a-z]+' });
  });

  it('Input passes events and the ref', () => {
    const onKeyDown = vi.fn();
    const onBlur = vi.fn();
    const ref = { current: null as Element | null };
    const el = show(<Input ref={ref} onKeyDown={onKeyDown} onBlur={onBlur} />);
    el.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }));
    el.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
    expect(onKeyDown).toHaveBeenCalledTimes(1);
    expect(onBlur).toHaveBeenCalledTimes(1);
    expect(ref.current).toBe(el);
  });

  it('Textarea keeps its default rows and takes a value', () => {
    const el = show(<Textarea value="hello" maxLength={20} wrap="hard" />) as HTMLTextAreaElement;
    expect(attrs(el)).toMatchObject({ rows: '3', maxlength: '20', wrap: 'hard' });
    expect(el.value).toBe('hello');
  });

  it('Button passes form attributes and keeps type button', () => {
    const el = show(<Button name="intent" value="save" formNoValidate aria-pressed="true" title="Save">Save</Button>);
    expect(attrs(el)).toMatchObject({ type: 'button', name: 'intent', value: 'save', formnovalidate: '', 'aria-pressed': 'true', title: 'Save' });
    expect(el.textContent).toBe('Save');
  });

  it('Button asChild puts the attributes on the child', () => {
    const el = show(<Button asChild data-track="cta"><a href="/x">Go</a></Button>);
    expect(el.tagName).toBe('A');
    expect(attrs(el)).toMatchObject({ href: '/x', 'data-track': 'cta' });
    expect(el.className).toContain('krate-button-primary');
  });

  it('Label has no empty for attribute, which would unlink a nested control', () => {
    expect(show(<Label>Name</Label>).hasAttribute('for')).toBe(false);
    expect(show(<Label htmlFor="x">Name</Label>).getAttribute('for')).toBe('x');
  });

  it('Checkbox and Switch put attributes on the input and classes on the label', () => {
    for (const C of [Checkbox, Switch]) {
      const onChange = vi.fn();
      const root = show(<C name="ok" value="yes" class="mine" aria-describedby="d" onChange={onChange}>Text</C>);
      const input = root.querySelector('input')!;
      expect(root.className).toContain('mine');
      expect(attrs(input)).toMatchObject({ type: 'checkbox', name: 'ok', value: 'yes', 'aria-describedby': 'd' });
      input.click();
      expect(onChange).toHaveBeenCalledTimes(1);
    }
  });

  it('Slider keeps its defaults', () => {
    expect(attrs(show(<Slider label="Volume" list="ticks" />))).toMatchObject({ min: '0', max: '100', step: '1', 'aria-label': 'Volume', list: 'ticks' });
  });

  it('NativeSelect takes children, a value and events', () => {
    const onChange = vi.fn();
    const el = show(<NativeSelect defaultValue="b" autoComplete="country" onChange={onChange}><option value="a">A</option><option value="b">B</option></NativeSelect>) as HTMLSelectElement;
    expect(el.value).toBe('b');
    el.value = 'a';
    el.dispatchEvent(new Event('change', { bubbles: true }));
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it('RadioGroup items are native radios', () => {
    const el = show(<RadioGroup label="Plan"><RadioGroupItem name="plan" value="pro" id="pro">Pro</RadioGroupItem></RadioGroup>).querySelector('.krate-radio-group')!;
    expect(attrs(el)).toMatchObject({ role: 'radiogroup', 'aria-label': 'Plan' });
    expect(attrs(el.querySelector('input')!)).toMatchObject({ type: 'radio', name: 'plan', value: 'pro', id: 'pro' });
  });

  it('OTPField and PasswordToggleField pass attributes on', () => {
    expect(attrs(show(<OTPField id="code" class="big" aria-describedby="d" />))).toMatchObject({ id: 'code', class: 'krate-otp-field big', 'aria-describedby': 'd' });
    const input = show(<PasswordToggleField name="pw" minLength={8} />).querySelector('input')!;
    expect(attrs(input)).toMatchObject({ type: 'password', name: 'pw', minlength: '8' });
    expect(input.hasAttribute('id')).toBe(false);
  });

  it('Form and its parts pass attributes on', () => {
    const el = show(<Form method="post" noValidate autoComplete="off"><FormField label="Name" data-row="1"><FormInput maxLength={5} aria-describedby="more" /></FormField><FormTextarea cols={9} /><FormSubmit variant="outline" name="go">Go</FormSubmit></Form>);
    expect(attrs(el)).toMatchObject({ method: 'post', novalidate: '', autocomplete: 'off' });
    expect(el.querySelector('.krate-form-field')!.getAttribute('data-row')).toBe('1');
    expect(attrs(el.querySelector('input')!)).toMatchObject({ maxlength: '5', 'aria-describedby': 'more' });
    expect(attrs(el.querySelector('textarea')!)).toMatchObject({ cols: '9' });
    expect(attrs(el.querySelector('button')!)).toMatchObject({ type: 'submit', name: 'go' });
  });
});

describe('Select', () => {
  it('puts the id and attributes on its button and the name on the hidden input', () => {
    const root = show(<Select options={[{ value: 'a', label: 'A' }]} name="pick" id="pick" defaultValue="a" aria-describedby="hint" />);
    expect(attrs(root.querySelector('button')!)).toMatchObject({ id: 'pick', 'aria-describedby': 'hint', role: 'combobox' });
    expect(attrs(root.querySelector('input[type=hidden]')!)).toMatchObject({ name: 'pick' });
  });
});
