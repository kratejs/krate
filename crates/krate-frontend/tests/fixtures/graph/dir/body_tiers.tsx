export function A() {
  "@server";
  return <div />;
}
export const B = () => {
  "@static";
  return <span />;
};
function C() {
  "use renderer";
  return <canvas />;
}
const D = function () {
  "@client";
  return <i />;
};
export default function E() {
  "use strict";
  "@renderer";
  return <b />;
}
const F = () => "@runtime";
export { C, D, F };
