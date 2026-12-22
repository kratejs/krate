import { Button, Sidebar } from "@krate/components";
import { signOut } from "../../actions/session";
import Topbar from "../../components/Topbar";
import { CustomersIcon, OverviewIcon, SettingsIcon, SignOutIcon } from "../../components/icons";
import { requireUser } from "../../lib/session";

export default async function DashboardLayout({ children }: { children: any }) {
  const user = await requireUser();
  const name = user.name ?? user.email ?? "User";

  return (
    <Sidebar.Layout>
      <a className="skip-link" href="#content">Skip to content</a>
      <Sidebar>
        <Sidebar.Header>
          <span className="logo" aria-hidden="true">k</span>
          <strong className="krate-sidebar-text">__PROJECT_DISPLAY_NAME__</strong>
        </Sidebar.Header>
        <Sidebar.Content>
          <Sidebar.Group>
            <Sidebar.Item href="/dashboard" exact icon={<OverviewIcon />}>Overview</Sidebar.Item>
            <Sidebar.Item href="/dashboard/customers" icon={<CustomersIcon />}>Customers</Sidebar.Item>
            <Sidebar.Item href="/dashboard/settings" icon={<SettingsIcon />}>Settings</Sidebar.Item>
          </Sidebar.Group>
        </Sidebar.Content>
        <Sidebar.Footer className="profile">
          <span className="initial" aria-hidden="true">{name.charAt(0).toUpperCase()}</span>
          <span className="krate-sidebar-text">
            <span className="profile-name">{name}</span>
            <span className="muted">{user.email}</span>
          </span>
          <form action={signOut}>
            <Button type="submit" variant="ghost" size="icon" aria-label="Sign out" title="Sign out">
              <SignOutIcon />
            </Button>
          </form>
        </Sidebar.Footer>
      </Sidebar>
      <Sidebar.Inset>
        <Topbar />
        <main id="content" className="content" tabIndex={-1}>{children}</main>
      </Sidebar.Inset>
    </Sidebar.Layout>
  );
}
