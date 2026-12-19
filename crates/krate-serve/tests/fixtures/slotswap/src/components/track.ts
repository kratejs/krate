export function track(name: string) {
  const w = window as any;
  w.__mounts = w.__mounts || {};
  w.__mounts[name] = (w.__mounts[name] || 0) + 1;
  w["__" + name] = "mounted";
  return () => { w["__" + name] = "unmounted"; };
}
