"use server";
import { revalidatePath } from "@krate/runtime/server";
export async function createShare(id: number) { revalidatePath("/shares"); return "/s/" + id; }
export async function revokeShare(id: number) { revalidatePath("/shares"); return id; }
export async function touchOrder(id: number) { revalidatePath("/order"); revalidatePath("/realorder"); return id; }
