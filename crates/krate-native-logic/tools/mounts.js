// Mounts and unmounts the menu 1,000 times, and 1,000 rows ten times.
globalThis.krateMounts = {
  async menu(times) {
    const b = document.getElementById('more');
    for (let i = 0; i < times * 2; i++) {
      b.click();
      if (i % 50 === 49) await new Promise((ok) => setTimeout(ok, 0));
    }
    return document.getElementById('menu') === null;
  },
  async rows(times) {
    for (let i = 0; i < times; i++) {
      document.getElementById('fill').click();
      await new Promise((ok) => setTimeout(ok, 0));
      document.getElementById('empty').click();
      await new Promise((ok) => setTimeout(ok, 0));
    }
    return document.getElementById('rows').children.length === 0;
  },
};
