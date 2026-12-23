import { Alert, Form } from "@krate/components";
import { redirect } from "@krate/runtime/server";
import { signIn } from "../actions/session";
import { auth } from "../auth";

export const metadata = { title: "Sign in - __PROJECT_DISPLAY_NAME__", description: "Sign in to __PROJECT_DISPLAY_NAME__." };
export const dynamic = "force-dynamic";

export default async function SignIn({ searchParams }: { searchParams: any }) {
  if (await auth.auth()) redirect("/dashboard");
  const { callbackUrl, error } = await searchParams;

  return (
    <main className="sign-in">
      <div className="sign-in-card">
        <span className="logo" aria-hidden="true">k</span>
        <h1>Sign in</h1>
        <p className="muted">to __PROJECT_DISPLAY_NAME__</p>
        <Form action={signIn} method="post">
          {error ? (
            <Alert variant="destructive">
              {error === "CredentialsSignin" ? "The email or password is wrong." : "Signing in does not work right now. Try again later."}
            </Alert>
          ) : null}
          <input type="hidden" name="callbackUrl" value={typeof callbackUrl === "string" ? callbackUrl : "/dashboard"} />
          <Form.Field label="Email">
            <Form.Input type="email" name="email" autoComplete="username" required />
          </Form.Field>
          <Form.Field label="Password">
            <Form.Input type="password" name="password" autoComplete="current-password" required />
          </Form.Field>
          <Form.Submit>Sign in</Form.Submit>
        </Form>
        {process.env.NODE_ENV === "production" ? null : (
          <p className="hint">
            The local account is <code>ADMIN_EMAIL</code> and <code>ADMIN_PASSWORD</code> in <code>.env</code>. Only <code>krate dev</code> shows this.
          </p>
        )}
      </div>
    </main>
  );
}
