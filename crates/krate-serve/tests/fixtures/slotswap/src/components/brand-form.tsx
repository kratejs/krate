"use client";
import { useContext, useEffect } from "react";
import { BotWs } from "./ws-context";
import { track } from "./track";
export function BrandForm() {
  const ws = useContext(BotWs);
  useEffect(() => track("y"), []);
  return <form id="y">{ws}</form>;
}
