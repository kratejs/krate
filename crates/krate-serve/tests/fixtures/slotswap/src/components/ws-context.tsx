"use client";
import { createContext, useEffect } from "react";
import { track } from "./track";
export const BotWs = createContext("none");
export function BotWorkspaceProvider({ value, children }: { value: string; children: any }) {
  useEffect(() => track("bwp"), []);
  return <BotWs.Provider value={value}>{children}</BotWs.Provider>;
}
