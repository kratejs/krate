import { mount } from "@krate/runtime";
import { Scene } from "./scene";

export function show(el: HTMLElement, color: () => string) {
  mount(() => <Scene color={color()} />, el);
}
