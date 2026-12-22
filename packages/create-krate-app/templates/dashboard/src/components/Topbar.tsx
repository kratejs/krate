"use client";
import { CommandDialog, Sidebar } from "@krate/components";

// What Ctrl+K and Cmd+K find.
const COMMANDS = [
  { value: "overview", label: "Overview", group: "Pages", href: "/dashboard", keywords: "home revenue" },
  { value: "customers", label: "Customers", group: "Pages", href: "/dashboard/customers" },
  { value: "settings", label: "Settings", group: "Pages", href: "/dashboard/settings", keywords: "theme dark light" },
  { value: "add", label: "Add customer", group: "Actions", href: "/dashboard/customers/new", keywords: "new create" },
];

/** The button of the sidebar (also Ctrl+B) and the command palette. */
export default function Topbar() {
  return (
    <header className="topbar">
      <Sidebar.Trigger />
      <CommandDialog items={COMMANDS}>Search</CommandDialog>
    </header>
  );
}
