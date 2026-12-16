async function load() {
  await Promise.resolve();
  return { outDir: "async-out", spa: false };
}
export default async () => {
  const c = await load();
  return { ...c, prefetch: "viewport" };
};
