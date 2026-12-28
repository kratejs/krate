import "server-only";
import { redirect } from "@krate/runtime/server";
import { auth } from "../auth";

/**
 * The signed-in user, or a redirect to the sign-in page. Call it in every page
 * and server action that reads or changes data: an action is a public endpoint.
 */
export async function requireUser() {
  const session = await auth.auth();
  if (!session) return redirect("/");
  return session.user;
}
