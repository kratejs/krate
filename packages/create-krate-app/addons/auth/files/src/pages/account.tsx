import { auth } from "../auth";

// Rendered for each request, because it reads the session.
export const dynamic = "force-dynamic";

async function signOut() {
  "use server";
  await auth.signOut({ redirectTo: "/account" });
}

export default async function Account() {
  const session = await auth.auth();

  return (
    <section className="hero">
      <Head>
        <title>Account</title>
        <meta name="description" content="Your account." />
      </Head>
      <h1 className="hero-title">Account</h1>
      {session ? (
        <>
          <p className="hero-subtitle">
            Signed in as {session.user.email ?? session.user.name}.
          </p>
          <form action={signOut}>
            <button className="btn btn-secondary" type="submit">
              Sign out
            </button>
          </form>
        </>
      ) : (
        <>
          <p className="hero-subtitle">You are not signed in.</p>
          <a
            className="btn btn-primary"
            href="/api/auth/signin?callbackUrl=/account"
          >
            Sign in
          </a>
        </>
      )}
    </section>
  );
}
