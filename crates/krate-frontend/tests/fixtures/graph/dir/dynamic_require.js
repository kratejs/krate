import("./lazy");
const m = await import(`./tpl`);
const n = import(`./tpl-${m}`);
require("./cjs");
const r = require('x');
const dyn = import(foo);
function inner() {
  return import("./inner").then((x) => require("./inner-req"));
}
const obj = { load: () => import("./in-object") };
const arr = [import("./in-array")];
if (r) { import("./in-if"); }
class K { m() { return import("./in-method"); } }
export const el = <div onClick={() => import("./in-jsx")} />;
export default inner;
