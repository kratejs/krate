"use client";
import { useContext, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { BotWs } from "./ws-context";
import { track } from "./track";
export function ModulesList() {
  const ws = useContext(BotWs);
  const [open, setOpen] = useState(false);
  useEffect(() => { setOpen(true); return track("x"); }, []);
  return <ul id="x">{ws}{open ? createPortal(<div id="x-portal">portal</div>, document.body) : null}</ul>;
}
