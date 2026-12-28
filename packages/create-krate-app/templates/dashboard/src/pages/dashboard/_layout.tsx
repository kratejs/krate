import { Avatar, Button, CommandDialog, Sidebar } from "@krate/components";
import { signOut } from "../../actions/session";
import { requireUser } from "../../lib/session";

// What Ctrl+K and Cmd+K find.
const COMMANDS = [
  { value: "overview", label: "Overview", group: "Pages", href: "/dashboard", keywords: "home revenue" },
  { value: "customers", label: "Customers", group: "Pages", href: "/dashboard/customers" },
  { value: "settings", label: "Settings", group: "Pages", href: "/dashboard/settings", keywords: "theme dark light" },
  { value: "add", label: "Add customer", group: "Actions", href: "/dashboard/customers/new", keywords: "new create" },
];

const icon = (name: string) => <Icon name={name} width="18" height="18" />;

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
            <Sidebar.Item href="/dashboard" exact icon={icon("lucide:layout-dashboard")}>Overview</Sidebar.Item>
            <Sidebar.Item href="/dashboard/customers" icon={icon("lucide:users")}>Customers</Sidebar.Item>
            <Sidebar.Item href="/dashboard/settings" icon={icon("lucide:settings-2")}>Settings</Sidebar.Item>
          </Sidebar.Group>
        </Sidebar.Content>
        <Sidebar.Footer className="profile">
          <span aria-hidden="true"><Avatar size="sm" fallback={name.charAt(0).toUpperCase()} /></span>
          <span className="krate-sidebar-text">
            <span className="profile-name">{name}</span>
            <span className="muted">{user.email}</span>
          </span>
          <form action={signOut}>
            <Button type="submit" variant="ghost" size="icon" aria-label="Sign out" title="Sign out">
              {icon("lucide:log-out")}
            </Button>
          </form>
        </Sidebar.Footer>
      </Sidebar>
      <Sidebar.Inset>
        <header className="topbar">
          <Sidebar.Trigger />
          <CommandDialog items={COMMANDS}>Search</CommandDialog>
        </header>
        <main id="content" className="content" tabIndex={-1}>{children}</main>
      </Sidebar.Inset>
    </Sidebar.Layout>
  );
}
