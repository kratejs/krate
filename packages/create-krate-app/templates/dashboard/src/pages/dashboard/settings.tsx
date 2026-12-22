import ResetData from "../../components/ResetData";
import ThemeSwitch from "../../components/ThemeSwitch";
import { requireUser } from "../../lib/session";

export const metadata = { title: "Settings - __PROJECT_DISPLAY_NAME__", description: "Appearance, account and data." };
export const dynamic = "force-dynamic";

export default async function Settings() {
  const user = await requireUser();

  return (
    <>
      <div className="page-head">
        <h1>Settings</h1>
      </div>
      <section className="panel setting">
        <div>
          <h2>Appearance</h2>
          <p className="muted">Light, dark, or what your system uses. Kept in this browser.</p>
        </div>
        <ThemeSwitch />
      </section>
      <section className="panel setting">
        <div>
          <h2>Account</h2>
          <p className="muted">You are signed in as {user.email}.</p>
        </div>
      </section>
      <section className="panel setting">
        <div>
          <h2>Sample data</h2>
          <p className="muted">Puts the customers this project started with back.</p>
        </div>
        <ResetData />
      </section>
    </>
  );
}
