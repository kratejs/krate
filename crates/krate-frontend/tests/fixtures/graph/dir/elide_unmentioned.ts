import { unused } from "./u";
import Default from "./side";
import { Shadowed } from "./shadow";
type X = Shadowed;
function f() { const o = { Shadowed: 1 }; return o; }
export { f };
