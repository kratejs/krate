import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { MAX_SEATS, parseCustomer, revenue, type CustomerQuery } from '../templates/dashboard/src/lib/customer.js';
import { customersUrl, readQuery } from '../templates/dashboard/src/lib/customer-query.js';
import { sampleCustomers } from '../templates/dashboard/src/lib/sample-data.js';
import { axisTicks, joinedSince, revenueByMonth } from '../templates/dashboard/src/lib/stats.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const cli = join(root, 'dist', 'index.js');
const now = new Date('2026-03-15T12:00:00Z');

describe('the customers table', () => {
  const start: CustomerQuery = { q: '', sort: 'created', dir: 'desc', page: 1 };

  it('keeps its state in the address', () => {
    expect(readQuery({})).toEqual(start);
    expect(customersUrl(start)).toBe('/dashboard/customers');
    const query: CustomerQuery = { q: 'a & b', sort: 'name', dir: 'asc', page: 3 };
    const url = new URL(customersUrl(query), 'http://localhost');
    expect(readQuery(Object.fromEntries(url.searchParams))).toEqual(query);
  });

  it('takes anything in the address without failing', () => {
    expect(readQuery({ q: ['x', 'y'], sort: 'toString', dir: 'up', page: '-3' })).toEqual({ ...start, q: 'x' });
    expect(readQuery({ page: 'NaN', q: 'x'.repeat(5000) }).q).toHaveLength(100);
    expect(readQuery({ page: '2.7' }).page).toBe(2);
  });
});

describe('the customer form', () => {
  const form = (values: Record<string, string>) => {
    const data = new FormData();
    for (const [name, value] of Object.entries({ name: 'Ada', email: 'Ada@Example.com', plan: 'team', status: 'active', seats: '5', notes: '', ...values })) data.set(name, value);
    return parseCustomer(data);
  };

  it('accepts a customer', () => {
    const { errors, input } = form({});
    expect(errors).toEqual({});
    expect(input).toEqual({ name: 'Ada', email: 'ada@example.com', plan: 'team', status: 'active', seats: 5, notes: '' });
  });

  it.each([
    ['name', ' '], ['name', 'x'.repeat(81)], ['email', 'ada'], ['plan', 'toString'], ['plan', ''], ['status', 'gone'],
    ['seats', '0'], ['seats', '1.5'], ['seats', 'many'], ['seats', String(MAX_SEATS + 1)], ['notes', 'x'.repeat(501)],
  ])('refuses %s %j and keeps what was typed', (field, value) => {
    const { errors, values } = form({ [field]: value });
    expect(Object.keys(errors)).toEqual([field]);
    expect(values[field]).toBe(value.trim());
  });
});

describe('the overview', () => {
  const customers = sampleCustomers(now);

  it('ends at the revenue of today', () => {
    const months = revenueByMonth(customers, now);
    expect(months).toHaveLength(12);
    expect(months[11].name).toBe('March 2026');
    expect(months[0].name).toBe('April 2025');
    expect(months[11].revenue).toBe(customers.reduce((sum, c) => sum + revenue(c), 0));
    for (let i = 1; i < 12; i++) expect(months[i].revenue).toBeGreaterThanOrEqual(months[i - 1].revenue);
    expect(joinedSince(customers, 30, now)).toBeGreaterThan(0);
  });

  it('has an axis for any amount', () => {
    for (const max of [0, 3, 97, 1240, 25_000, 1e7]) {
      const ticks = axisTicks(max);
      expect(ticks[0]).toBe(0);
      expect(ticks[ticks.length - 1]).toBeGreaterThanOrEqual(max);
      expect(ticks.length).toBeLessThanOrEqual(6);
    }
  });

  it('has samples that pass the form and do not repeat', () => {
    expect(new Set(customers.map((c) => c.email)).size).toBe(customers.length);
    for (const customer of customers) {
      const data = new FormData();
      for (const [name, value] of Object.entries(customer)) data.set(name, String(value));
      expect(parseCustomer(data).errors, customer.name).toEqual({});
    }
  });
});

describe('the customer store', () => {
  let dir: string;
  let store: typeof import('../templates/dashboard/src/lib/customers.js');
  const query: CustomerQuery = { q: '', sort: 'name', dir: 'asc', page: 1 };

  beforeAll(async () => {
    dir = mkdtempSync(join(tmpdir(), 'krate dashboard é '));
    vi.stubEnv('DATA_FILE', join(dir, 'data', 'customers.json'));
    store = await import('../templates/dashboard/src/lib/customers.js');
  });

  afterAll(() => {
    vi.unstubAllEnvs();
    rmSync(dir, { recursive: true, force: true });
  });

  it('starts with the samples, sorted and in pages', async () => {
    const first = await store.findCustomers(query);
    expect(first.total).toBe(48);
    expect(first.customers).toHaveLength(store.PAGE_SIZE);
    expect(first.customers[0].name).toBe('Alder Labs');
    const last = await store.findCustomers({ ...query, page: 5 });
    expect(last.customers).toHaveLength(8);
    const best = await store.findCustomers({ ...query, sort: 'revenue', dir: 'desc' });
    expect(revenue(best.customers[0])).toBeGreaterThanOrEqual(revenue(best.customers[1]));
    expect((await store.findCustomers({ ...query, q: 'COFFEE' })).customers.map((c) => c.name)).toEqual(['Thistle Coffee']);
  });

  it('adds, changes, deletes and restores', async () => {
    const input = { name: 'Zeta', email: 'z@example.com', plan: 'team', status: 'active', seats: 2, notes: '' } as const;
    const id = await store.createCustomer(input);
    expect(await store.emailTaken('z@example.com')).toBe(true);
    expect(await store.emailTaken('z@example.com', id)).toBe(false);
    await store.updateCustomer(id, { ...input, seats: 9 });
    expect((await store.getCustomer(id))?.seats).toBe(9);
    await store.deleteCustomer(id);
    expect(await store.getCustomer(id)).toBeUndefined();
    expect(await store.emailTaken('z@example.com')).toBe(false);
    await store.restoreCustomer(id);
    expect(await store.getCustomer(id)).not.toHaveProperty('deletedAt');
    await store.resetCustomers();
    expect(await store.allCustomers()).toHaveLength(48);
    expect(readdirSync(join(dir, 'data'))).toEqual(['customers.json']);
  });
});

describe.skipIf(!existsSync(cli))('--template dashboard', () => {
  let dir: string;
  const scaffold = (name: string, ...args: string[]) => {
    const res = spawnSync(process.execPath, [cli, name, '--template', 'dashboard', '--skip-install', '--no-git', ...args], { cwd: dir, encoding: 'utf-8', stdio: ['ignore', 'pipe', 'pipe'] });
    expect(res.stderr).toBe('');
    return { out: res.stdout, read: (rel: string) => readFileSync(join(dir, name, rel), 'utf-8'), has: (rel: string) => existsSync(join(dir, name, rel)) };
  };
  beforeAll(() => {
    dir = mkdtempSync(join(tmpdir(), 'krate-dash-'));
  });

  afterAll(() => rmSync(dir, { recursive: true, force: true }));

  it('makes the secrets of each project, in a file git ignores', () => {
    const one = scaffold('one');
    const two = scaffold('two');
    const value = (text: string, name: string) => new RegExp(`^${name}=(.*)$`, 'm').exec(text)?.[1];
    for (const [name, length] of [['AUTH_SECRET', 44], ['ADMIN_PASSWORD', 16]] as const) {
      expect(value(one.read('.env'), name)).toHaveLength(length);
      expect(value(one.read('.env'), name)).not.toBe(value(two.read('.env'), name));
      expect(value(one.read('.env.example'), name)).toBe('');
      expect(one.out).not.toContain(value(one.read('.env'), name));
    }
    expect(one.read('.gitignore')).toMatch(/^\.env$/m);
    expect(one.read('.gitignore')).toMatch(/^data\/$/m);
    expect(one.out).toContain('ADMIN_PASSWORD');
  });

  it('is a starter of its own, without the files of the others', () => {
    const app = scaffold('plain', '--with', 'auth');
    for (const rel of ['src/components/Counter.tsx', 'src/components/Counter.module.css', 'src/pages/about.tsx', 'src/pages/account.tsx', 'dashboard.json']) expect(app.has(rel), rel).toBe(false);
    expect(app.read('src/pages/dashboard/_layout.tsx')).toContain('<strong className="krate-sidebar-text">Plain</strong>');
    expect(app.read('README.md')).not.toContain('## Add-ons');
  });

  it('keeps customers in a database with --with drizzle, and works with --tailwind', () => {
    const app = scaffold('full', '--with', 'drizzle', '--tailwind');
    expect(app.read('src/lib/customers.ts')).toContain('drizzle-orm');
    expect(app.has('src/db/schema/customers.ts')).toBe(true);
    // An example that anyone could read.
    expect(app.has('src/api/notes.ts')).toBe(false);
    expect(app.read('src/styles/global.css')).toContain('@import "tailwindcss";');
    expect(app.has('src/styles/app.css')).toBe(true);
  });

  it('offers the same functions from the file and the database', () => {
    const names = (rel: string) => [...readFileSync(join(root, rel), 'utf-8').matchAll(/^export (?:async function|const) (\w+)/gm)].map((m) => m[1]).sort();
    expect(names('addons/drizzle/files-for-dashboard/src/lib/customers.ts')).toEqual(names('templates/dashboard/src/lib/customers.ts'));
  });
});
