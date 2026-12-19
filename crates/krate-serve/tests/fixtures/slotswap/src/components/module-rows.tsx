"use client";
import { useContext, useEffect } from "react";
import { BotWs } from "./ws-context";
import { track } from "./track";
export function ModuleRows() {
  const ws = useContext(BotWs);
  useEffect(() => track("w"), []);
  return <ol id="w">{ws}</ol>;
}
