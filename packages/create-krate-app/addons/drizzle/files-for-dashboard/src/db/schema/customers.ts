import { integer, sqliteTable, text } from "drizzle-orm/sqlite-core";
import type { Plan, Status } from "../../lib/customer";

export const customers = sqliteTable("customers", {
  id: text("id").primaryKey(),
  name: text("name").notNull(),
  email: text("email").notNull(),
  plan: text("plan").$type<Plan>().notNull(),
  status: text("status").$type<Status>().notNull(),
  seats: integer("seats").notNull(),
  notes: text("notes").notNull(),
  // ISO times, which sort as text.
  createdAt: text("created_at").notNull(),
  deletedAt: text("deleted_at"),
});
