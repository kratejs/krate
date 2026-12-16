export default ({ command, mode, isDev, dev }: { command: string; mode: string; isDev: boolean; dev: boolean }) => ({
  site: { name: `${command}/${mode}/${isDev}/${dev}` },
  sourcemap: isDev,
});
