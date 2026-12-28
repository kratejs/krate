import "server-only";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { sampleCustomers } from "./sample-data";
import { revenue, type Customer, type CustomerInput, type CustomerQuery } from "./customer";

// The one module that knows where customers are kept: a JSON file, which one
// server can use without any setup. For a database, write these functions again
// (they are async for that reason); nothing else has to change.

const FILE = resolve(process.env.DATA_FILE ?? "data/customers.json");
const UNDO_TIME = 24 * 60 * 60 * 1000;

type Row = Customer & { deletedAt?: string };

function read(): Row[] {
  let text: string;
  try {
    text = readFileSync(FILE, "utf-8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    const rows = sampleCustomers(new Date());
    write(rows);
    return rows;
  }
  return JSON.parse(text);
}

// Written beside the file and moved over it, so a reader never sees half of it.
function write(rows: Row[]): void {
  mkdirSync(dirname(FILE), { recursive: true });
  writeFileSync(`${FILE}.tmp`, JSON.stringify(rows, null, 2));
  renameSync(`${FILE}.tmp`, FILE);
}

function change(edit: (rows: Row[]) => Row[]): void {
  const recent = Date.now() - UNDO_TIME;
  write(edit(read()).filter((row) => !row.deletedAt || Date.parse(row.deletedAt) > recent));
}

const present = () => read().filter((row) => !row.deletedAt);

const compare: Record<CustomerQuery["sort"], (a: Customer, b: Customer) => number> = {
  name: (a, b) => a.name.localeCompare(b.name),
  plan: (a, b) => a.plan.localeCompare(b.plan),
  status: (a, b) => a.status.localeCompare(b.status),
  revenue: (a, b) => revenue(a) - revenue(b),
  created: (a, b) => a.createdAt.localeCompare(b.createdAt),
};

export const PAGE_SIZE = 10;

/** One page of the customers that match, and how many match. */
export async function findCustomers({ q, sort, dir, page }: CustomerQuery): Promise<{ customers: Customer[]; total: number }> {
  const words = q.toLowerCase();
  const found = present().filter((row) => row.name.toLowerCase().includes(words) || row.email.includes(words));
  found.sort((a, b) => (dir === "asc" ? 1 : -1) * compare[sort](a, b) || a.id.localeCompare(b.id));
  return { customers: found.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE), total: found.length };
}

export async function allCustomers(): Promise<Customer[]> {
  return present();
}

export async function getCustomer(id: string): Promise<Customer | undefined> {
  return present().find((row) => row.id === id);
}

export async function emailTaken(email: string, exceptId?: string): Promise<boolean> {
  return present().some((row) => row.email === email && row.id !== exceptId);
}

export async function createCustomer(input: CustomerInput): Promise<string> {
  const id = crypto.randomUUID();
  change((rows) => [...rows, { ...input, id, createdAt: new Date().toISOString() }]);
  return id;
}

export async function updateCustomer(id: string, input: CustomerInput): Promise<void> {
  change((rows) => rows.map((row) => (row.id === id ? { ...row, ...input } : row)));
}

/** Deleted customers can be restored for a day. */
export async function deleteCustomer(id: string): Promise<void> {
  change((rows) => rows.map((row) => (row.id === id ? { ...row, deletedAt: new Date().toISOString() } : row)));
}

export async function restoreCustomer(id: string): Promise<void> {
  change((rows) => rows.map(({ deletedAt, ...row }) => (row.id === id || !deletedAt ? row : { ...row, deletedAt })));
}

export async function resetCustomers(): Promise<void> {
  write(sampleCustomers(new Date()));
}
