"use client";
import { useEffect, useState } from "react";
import { Canvas } from "fake-canvas";
import { usePathname, useRouter, useSearchParams } from "@krate/runtime";
export function RealFilters() {
  const router = useRouter();
  const pathname = usePathname();
  const params = useSearchParams();
  const [value, setValue] = useState(params.get("q") ?? "");
  useEffect(() => { (window as any).__mounts = ((window as any).__mounts || 0) + 1; }, []);
  return (
    <div className="filters">
      <Canvas width={1} height={1} />
      <input id="search" aria-label="Search" value={value} onChange={(e: any) => setValue(e.currentTarget.value)} onKeyDown={(e: any) => {
        if (e.key === "Enter") router.replace(pathname + "?q=" + encodeURIComponent(value), { scroll: false });
        if (e.key === "Escape") { setValue(""); router.replace(pathname, { scroll: false }); }
      }} />
      <output id="seen">{params.get("q") ?? ""}</output>
    </div>
  );
}
