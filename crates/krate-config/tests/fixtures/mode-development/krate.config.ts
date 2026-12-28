export default ({ mode, isDev }: { mode: string; isDev: boolean }) => ({
  site: { name: process.env.KRATE_FIXTURE_NAME ?? "unset", description: `${mode} ${isDev} ${process.env.NODE_ENV}` },
});
