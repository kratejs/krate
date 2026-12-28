import "server-only";
import { and, asc, count, desc, eq, isNull, like, lt, ne, or, sql } from "drizzle-orm";
import { db } from "../db";
import { customers } from "../db/schema/customers";
import { sampleCustomers } from "./sample-data";
import { PLANS, type Customer, type CustomerInput, type CustomerQuery } from "./customer";

// The one module that knows where customers are kept: the database of src/db.

const UNDO_TIME = 24 * 60 * 60 * 1000;

const present = isNull(customers.deletedAt);

const price = sql.join(Object.entries(PLANS).map(([plan, dollars]) => sql`when ${plan} then ${dollars}`), sql` `);
const revenue = sql`case when ${customers.status} = 'active' then ${customers.seats} * (case ${customers.plan} ${price} end) else 0 end`;

const columns = {
  name: sql`lower(${customers.name})`,
  plan: customers.plan,
  status: customers.status,
  revenue,
  created: customers.createdAt,
};

export const PAGE_SIZE = 10;

/** One page of the customers that match, and how many match. */
export async function findCustomers({ q, sort, dir, page }: CustomerQuery): Promise<{ customers: Customer[]; total: number }> {
  const words = `%${q.replace(/[%_]/g, "")}%`;
  const found = and(present, or(like(customers.name, words), like(customers.email, words)));
  const [rows, [{ total }]] = await Promise.all([
    db
      .select()
      .from(customers)
      .where(found)
      .orderBy((dir === "asc" ? asc : desc)(columns[sort]), asc(customers.id))
      .limit(PAGE_SIZE)
      .offset((page - 1) * PAGE_SIZE),
    db.select({ total: count() }).from(customers).where(found),
  ]);
  return { customers: rows, total };
}

export async function allCustomers(): Promise<Customer[]> {
  return db.select().from(customers).where(present);
}

export async function getCustomer(id: string): Promise<Customer | undefined> {
  const [row] = await db.select().from(customers).where(and(eq(customers.id, id), present));
  return row;
}

export async function emailTaken(email: string, exceptId = ""): Promise<boolean> {
  const rows = await db
    .select({ id: customers.id })
    .from(customers)
    .where(and(eq(customers.email, email), ne(customers.id, exceptId), present))
    .limit(1);
  return rows.length > 0;
}

export async function createCustomer(input: CustomerInput): Promise<string> {
  const id = crypto.randomUUID();
  await db.insert(customers).values({ ...input, id, createdAt: new Date().toISOString() });
  return id;
}

export async function updateCustomer(id: string, input: CustomerInput): Promise<void> {
  await db.update(customers).set(input).where(eq(customers.id, id));
}

/** Deleted customers can be restored for a day. */
export async function deleteCustomer(id: string): Promise<void> {
  await db.delete(customers).where(lt(customers.deletedAt, new Date(Date.now() - UNDO_TIME).toISOString()));
  await db.update(customers).set({ deletedAt: new Date().toISOString() }).where(eq(customers.id, id));
}

export async function restoreCustomer(id: string): Promise<void> {
  await db.update(customers).set({ deletedAt: null }).where(eq(customers.id, id));
}

export async function resetCustomers(): Promise<void> {
  await db.batch([db.delete(customers), db.insert(customers).values(sampleCustomers(new Date()))]);
}
