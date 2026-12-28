"use client";
import { createContext, useContext, useState, useEffect, createElement as h } from "react";
const Ctx = createContext({ mode: "none", setMode() {} });
export function ModeProvider({ initial, children }) {
  const [mode, setMode] = useState(initial);
  useEffect(() => {
    const c = document.documentElement.classList;
    c.remove("day", "night");
    c.add(mode);
  }, [mode]);
  return h(Ctx.Provider, { value: { mode, setMode } },
    h("script", { dangerouslySetInnerHTML: { __html: "document.documentElement.classList.add(" + JSON.stringify(initial) + ")" } }),
    children);
}
export function useMode() { return useContext(Ctx); }
