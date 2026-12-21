import { createRoot, mount } from "@krate/runtime";
import { Globe } from "./globe";

// The race loads this module with import() when it nears the viewport, so
// three.js and the scene stay out of the page's own script. The accessors
// read the race's signals: the scene follows them like any other signal.
export function mountGlobe(
  slot: HTMLElement,
  state: { cityId: () => string; running: () => boolean; calm: boolean; onPick: (id: string) => void },
) {
  slot.textContent = "";
  return createRoot((dispose) => {
    mount(() => <Globe cityId={state.cityId()} running={state.running()} calm={state.calm} onPick={state.onPick} />, slot);
    return dispose;
  });
}
