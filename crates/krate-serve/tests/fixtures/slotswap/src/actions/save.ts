"use server";
import { revalidatePath } from "@krate/runtime/server";
export async function save() { revalidatePath("/ws/bot/elsewhere"); return true; }
