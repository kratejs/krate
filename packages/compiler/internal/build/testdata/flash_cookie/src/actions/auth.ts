"use server";

// Returns the typed values with the error, the way a form that refills itself does.
export async function signIn(_prev: { error: string; name?: string; pass?: string }, formData: FormData) {
  return { error: "Wrong name or password", name: String(formData.get("name") || ""), pass: String(formData.get("password") || "") };
}
