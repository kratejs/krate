// Run with: krate native test --renderer native --window cpu
import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { launch, poll, type App, type Page } from "@krate/app/driver";

let app: App;
let page: Page;

before(async () => {
  app = await launch();
  page = app.page();
  // The initial List call in the effect must have completed.
  await page.waitFor("#list li");
});

after(async () => {
  await app?.close();
});

// Count the shell's completed calls, including failures. Counting DOM rows
// alone misses a duplicate Toggle that gets cancelled out by a later call.
async function hostCalls(module: string) {
  const bytes = await page.evaluate(async () => {
    const response = await fetch("/__krate/dev/events");
    return Array.from(new Uint8Array(await response.arrayBuffer()));
  });
  const frames = Buffer.from(bytes);
  const calls: string[] = [];
  for (let i = 0; i < frames.length; ) {
    const end = i + 4 + frames.readUInt32BE(i);
    const { ev } = JSON.parse(frames.toString("utf8", i + 4, end));
    assert.equal(frames.readUInt16BE(end), 0, "events have no binary attachments");
    if (ev.kind === "call" && ev.fn.startsWith(module) && ev.fn !== "src/lib/tasks.List") {
      calls.push(ev.fn + (ev.code ? " " + ev.code : ""));
    }
    i = end + 2;
  }
  return calls;
}

const seed = { id: 1, title: "Read the Krate Native docs", done: false };
const added = { id: 2, title: "Buy milk", done: false };

async function checkTasks(expected: (typeof seed)[], error = "") {
  const count = "Open tasks: " + expected.filter((t) => !t.done).length;
  const labels = expected.map((t) => (t.done ? "done " : "open ") + t.title);
  // The signal and the refreshed list arrive independently.
  await poll(async () => {
    const snapshot = await page.evaluate(() => ({
      count: document.getElementById("open")?.textContent,
      labels: Array.from(document.querySelectorAll("#list li"), (el) => el.textContent),
      error: document.getElementById("error")?.textContent,
    }));
    assert.deepEqual(snapshot, { count, labels, error });
    return true;
  });
  assert.deepEqual(await page.call("src/lib/tasks.List"), expected);
}

test("the hydrated page calls the TypeScript greeting once", async () => {
  const manifest = JSON.parse(readFileSync(join(process.env.KRATE_TEST_APP!, "app.json"), "utf8"));
  if (manifest.renderer === "native") {
    assert.equal(manifest.logic, undefined);
    assert.match(await page.evaluate(() => navigator.userAgent), /KrateNative\/\S+ QuickJS/);
  }
  assert.equal(await page.text("#greeting"), "");
  await page.click("#greet");
  await page.waitFor(() => document.getElementById("greeting")?.textContent !== "");
  assert.equal(await page.text("#greeting"), "Hello, world, from the host.");
  assert.deepEqual(await hostCalls("src/lib/notes.host."), ["src/lib/notes.host.greet"]);
});

test("add, toggle twice and handle a missing task without another mutation", async () => {
  await checkTasks([seed]);
  await page.fill("#title", added.title);
  await page.click("#add");
  await checkTasks([seed, added]);
  await page.click("#list li:last-child .toggle");
  await checkTasks([seed, { ...added, done: true }]);
  await page.click("#list li:last-child .toggle");
  await checkTasks([seed, added]);
  await page.click("#missing");
  await checkTasks([seed, added], "not_found: no task 9999");
  assert.deepEqual(await hostCalls("src/lib/tasks."), [
    "src/lib/tasks.Add",
    "src/lib/tasks.Toggle",
    "src/lib/tasks.Toggle",
    "src/lib/tasks.Toggle not_found",
  ]);
});

test("the page threw no errors", async () => {
  assert.deepEqual(await page.errors(), []);
});
