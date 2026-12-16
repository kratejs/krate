// Warnings print in config-warning, then plugin-warning order; none fatal.
export default {
  notAKey: 1,
  checks: { failOn: "warning", typo: true },
  plugins: [{ name: "robots", options: { disalow: "/" } }],
};
