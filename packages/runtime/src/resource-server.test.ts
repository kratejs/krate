// @vitest-environment node
import { expect, test } from 'vitest';
import { createResource } from './resource';

test('shares nothing between server renders and requests nothing', async () => {
  let calls = 0;
  const render = () => createResource(undefined, async () => ++calls, { key: 'me' });
  const [first, actions] = render();
  actions.mutate(() => 42);
  expect(first()).toBe(42);
  const [second] = render();
  expect([second(), second.loading, second.state]).toEqual([undefined, true, 'unresolved']);
  await new Promise((r) => setTimeout(r, 5));
  expect(calls).toBe(0);
});

test('renders initial data on the server', () => {
  const [user] = createResource(undefined, async () => 'x', { key: 'me', initialData: 'server' });
  expect([user(), user.loading, user.state]).toEqual(['server', false, 'ready']);
});
