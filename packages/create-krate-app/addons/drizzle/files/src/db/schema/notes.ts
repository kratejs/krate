import { integer, sqliteTable, text } from "drizzle-orm/sqlite-core";

// An example table. Every file in this folder is part of the schema.
export const notes = sqliteTable("notes", {
  id: integer("id").primaryKey({ autoIncrement: true }),
  text: text("text").notNull(),
  createdAt: integer("created_at", { mode: "timestamp" })
    .notNull()
    .$defaultFn(() => new Date()),
});
