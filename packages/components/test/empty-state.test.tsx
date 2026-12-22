import { expect, test } from 'vitest';
import { EmptyState } from '../src/empty-state/empty-state';

test('EmptyState renders only the parts it is given', () => {
  const full = EmptyState({ title: 'No messages', description: 'Nothing yet', action: 'Write one' }) as HTMLElement;
  expect(full.querySelector('.krate-empty-state-title')!.textContent).toBe('No messages');
  expect(full.querySelector('.krate-empty-state-action')!.textContent).toBe('Write one');
  const bare = EmptyState({ title: 'Empty' }) as HTMLElement;
  expect(bare.children).toHaveLength(1);
});
