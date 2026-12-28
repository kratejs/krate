export default {
  checks: {
    a11y: "warning",
    seo: false,
    perf: true,
    rules: { "a11y/img-alt": "off", "seo/title": "ERR", "perf/js-budget": false, "perf/route-budget": true },
    ignore: ["seo/canonical", "custom/thing"],
    budget: { js: 100, hydration: 40.5, islandJS: 60, route: 300 },
    failOn: "Warning",
    custom: ["./checks/rule.ts", "  ", ""],
  },
};
