"use server";
import { AuthError } from "@krate/auth";
import { redirect } from "@krate/runtime/server";
import { auth } from "../auth";

/** Signs in and goes to `callbackUrl`, or back to the form with what went wrong. */
export async function signIn(form: FormData): Promise<void> {
  const callbackUrl = String(form.get("callbackUrl") || "/dashboard");
  try {
    await auth.signIn("credentials", {
      email: String(form.get("email") ?? ""),
      password: String(form.get("password") ?? ""),
      redirectTo: callbackUrl,
    });
  } catch (error) {
    if (!(error instanceof AuthError)) throw error; // the redirect of a sign-in that worked
    if (error.type !== "CredentialsSignin") console.error(error);
    redirect(`/?${new URLSearchParams({ error: error.type, callbackUrl })}`);
  }
}

export async function signOut(): Promise<void> {
  await auth.signOut({ redirectTo: "/" });
}
