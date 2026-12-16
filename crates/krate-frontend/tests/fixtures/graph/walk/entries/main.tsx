import { a } from "../src/a";
import "../src/side.css";
import raw from "../src/data.txt?raw";
import data from "../src/data.json";
import { helper } from "@lib/helper";
import missing from "./missing";
import pkg from "not-installed-pkg";
import type { T } from "../src/types";
export * from "../src/reexported";
export default function Main() { return <div>{a}{raw}{helper}{String(data)}{missing}{pkg}</div>; }
const lazy = () => import("../src/lazy");
