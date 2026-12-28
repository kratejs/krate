// Go reflects SidebarConfig by Go field names, so its json keys are reported.
export default {
  plugins: [
    { name: "docs", options: { sidebar: { from: "file", file: "sidebar.json" } } },
    { name: "docs", options: { sidebar: [{ title: "A", url: "/a", children: [{ title: "B", nope: 1 }] }] } },
    { name: "docs", options: { sidebar: "auto" } },
  ],
};
