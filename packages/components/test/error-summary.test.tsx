import { describe, expect, it } from 'vitest';
import { FormErrorSummary, listErrors } from '../src/form/error-summary';

describe('Form.ErrorSummary', () => {
  it('reads both error shapes', () => {
    expect(listErrors({ email: ['Bad', 'Taken'], name: 'Missing', age: undefined, city: [] })).toEqual([
      { field: 'email', message: 'Bad' }, { field: 'email', message: 'Taken' }, { field: 'name', message: 'Missing' },
    ]);
    expect(listErrors([{ message: 'Try again' }, { field: 'a', message: '' }])).toEqual([{ message: 'Try again' }]);
    expect(listErrors(null)).toEqual([]);
  });

  it('is empty without errors, and a named group of links with them', () => {
    expect((FormErrorSummary({}) as unknown as HTMLElement).querySelector('.krate-error-summary')).toBeNull();
    const el = (FormErrorSummary({ errors: { email: 'Enter an email' } }) as unknown as HTMLElement).querySelector('.krate-error-summary')!;
    expect(el.querySelector('#' + el.getAttribute('aria-labelledby'))!.textContent).toBe('There is a problem');
    expect(el.getAttribute('tabindex')).toBe('-1');
    expect(el.querySelector('a')!.getAttribute('href')).toBe('#email');
  });
});
