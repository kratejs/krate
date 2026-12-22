import { desc } from "drizzle-orm";
import { db } from "../db";
import { notes } from "../db/schema/notes";

export async function GET() {
  const latest = await db.select().from(notes).orderBy(desc(notes.id)).limit(50);
  return Response.json(latest);
}
