// Chromium accepts a click count. The native document infers it from the
// interval between presses, so separate gestures but keep their taps together.
export async function press(e, at, target, count, mods = 0, button = 0, hold = false) {
  if (!e.dry && e.clicked !== undefined) {
    const since = performance.now() - e.clicked;
    if (since < 700) await new Promise((r) => setTimeout(r, 700 - since));
  }
  const [x, y] = await target();
  at.x = x;
  at.y = y;
  await e.mouse('move', x, y, 0, hold ? 0 : mods, 1);
  for (let i = 1; i <= count; i++) {
    await e.mouse('down', x, y, button, mods, i, !hold);
    // Starting a new page or resolving its target can take most of the
    // interval. Start the clock only after the last down was delivered.
    e.clicked = performance.now();
    if (!hold || i < count) await e.mouse('up', x, y, button, mods, i, !hold);
  }
}
