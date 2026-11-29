"use server";

import { redirect } from "@krate/runtime/server";

export async function goAbout(_formData: FormData) {
  redirect("/about");
}

export async function login(_prev: { error: string }, formData: FormData) {
  if (String(formData.get("user") || "") === "") return { error: "user is required" };
  redirect("/account");
}

// Next accepts an absolute URL on the site's own origin.
export async function goAbsolute(_prev: { error: string }, formData: FormData) {
  redirect(String(formData.get("origin") || "") + "/about");
}
