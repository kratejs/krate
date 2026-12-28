export default {
  plugins: [
    { name: "docs", options: { title: 5 } },
    { name: "docs", options: { search: "yes" } },
    { name: "docs", options: { search: { maxResults: "many" } } },
    { name: "docs", options: { links: [{ icon: 1 }] } },
    { name: "docs", options: { toc: "no", rootLayout: "yes" } },
    { name: "docs", options: { sidebar: 5 } },
    { name: "docs", options: { sidebar: [{ title: 3 }] } },
    { name: "docs", options: { sidebar: { from: 1 } } },
    { name: "docs", options: { sidebar: ["x"] } },
  ],
};
