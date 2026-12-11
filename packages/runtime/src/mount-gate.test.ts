import { describe, expect, it } from 'vitest';
import { krateCondActivity, krateOwner } from './effects.js';
import { onMount } from './signal.js';

const settle = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

describe('onMount of a hydrated component', () => {
  it('waits until the hidden content the component sits in is shown', async () => {
    const ran: string[] = [];
    // A page scope, then a lazy component and a component nested in it, both
    // inside the content branch of a Suspense boundary that shows its fallback.
    krateOwner('gate-page', null);
    onMount(() => ran.push('page'));
    krateOwner('gate-lazy', 'gate-page', [['s-gate-1', 'c', 0]]);
    onMount(() => ran.push('lazy'));
    krateOwner('gate-nested', 'gate-lazy', [['s-gate-1', 'c', 0]]);
    onMount(() => ran.push('nested'));
    krateOwner(null);

    await settle();
    expect(ran).toEqual(['page']);

    // The boundary reveals its content.
    krateCondActivity('s-gate-1', 'c');
    await settle();
    expect(ran).toEqual(['page', 'lazy', 'nested']);

    // Hiding and showing the content again does not run them a second time.
    krateCondActivity('s-gate-1', 'a');
    krateCondActivity('s-gate-1', 'c');
    await settle();
    expect(ran).toEqual(['page', 'lazy', 'nested']);
  });

  it('runs at once in content that is already shown, and outside any component', async () => {
    const ran: string[] = [];
    krateOwner('gate-shown', null, [['s-gate-2', 'c', 1]]);
    onMount(() => ran.push('shown'));
    krateOwner(null);
    onMount(() => ran.push('none'));
    await settle();
    expect(ran).toEqual(['shown', 'none']);
  });

  it('holds a component without a condition of its own under a hidden parent', async () => {
    const ran: string[] = [];
    krateOwner('gate-parent', null, [['s-gate-3', 'c', 0]]);
    krateOwner('gate-child', 'gate-parent');
    onMount(() => ran.push('child'));
    krateOwner(null);
    await settle();
    expect(ran).toEqual([]);
    krateCondActivity('s-gate-3', 'c');
    await settle();
    expect(ran).toEqual(['child']);
  });
});
