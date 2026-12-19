"use client";
import { useContext, useEffect } from "react";
import { BotWs } from "./ws-context";
import { track } from "./track";
export function ModuleDetail({ name }: { name: string }) {
  const ws = useContext(BotWs);
  useEffect(() => track("v"), []);
  return <article id="v">{name} {ws}</article>;
}
