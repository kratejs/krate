"use client";
import { useContext, useEffect, useState } from "react";
import { BotWs } from "./ws-context";
import { track } from "./track";
import { save } from "../actions/save";
export function SaveBar() {
  const ws = useContext(BotWs);
  const [note, setNote] = useState("");
  useEffect(() => track("z"), []);
  return <div id="z">{ws}<button id="save" onClick={async () => { await save(); setNote("saved"); }}>save</button>{note}</div>;
}
