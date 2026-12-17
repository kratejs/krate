import { createSignal, type Signal } from "@krate/runtime";
const [tasks, setTasks] = createSignal<Task[]>([]);
const pick = <T,>(xs: T[], f: (x: T) => boolean): T | undefined => xs.find(f);
function wrap<T extends object>(v: T): Map<string, Array<T>> { return new Map(); }
type A = Record<string, number | null>;
const re = /a+b*\/c[^d]/gi, s = `x ${1 + 2} y`;
enum Color { Red = 1, Green }
@decorator class Box<T> implements Iface { #secret?: T; static readonly n = 0x1f_ff; }
