// Reactive structure in a real browser, on /counter/list: a keyed list follows its signal
// (rows added, removed and moved keep their nodes and state), and a part that returns a view
// hides it and creates it again, with working events and reactive text inside. Run against a
// running hello server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node list.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  const problems = [];
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));

  await page.goto(`${base}/counter/list`, { waitUntil: "networkidle" });
  // Tag the server's rows: hydration must bind them, and moving a row must keep it.
  await page.evaluate(() => {
    for (const row of document.querySelectorAll(".checklist li")) row.dataset.server = "";
  });
  const state = () =>
    page.evaluate(() => ({
      ids: [...document.querySelectorAll(".checklist li")].map((li) => li.dataset.id),
      texts: [...document.querySelectorAll(".checklist li")].map((li) => li.textContent.replace(/Up|Flag|Remove/g, "").trim()),
      server: [...document.querySelectorAll(".checklist li")].map((li) => "server" in li.dataset),
      ticked: [...document.querySelectorAll(".checklist li input")].map((box) => box.checked),
      left: document.querySelector(".checklist .left").textContent,
      toggle: document.querySelector(".checklist .toggle").textContent.trim(),
      lists: document.querySelectorAll(".checklist ul").length,
    }));
  const row = (id, button) => `.checklist li[data-id="${id}"] button.${button}`;

  assert.deepEqual(await state(), {
    ids: ["1", "2", "3"],
    texts: ["Make the beds", "Clean the windows", "Restock the minibar"],
    server: [true, true, true],
    ticked: [false, false, false],
    left: "3",
    toggle: "Hide",
    lists: 1,
  });

  // Moving a row keeps its node, so a ticked box stays ticked.
  await page.check('.checklist li[data-id="2"] input');
  await page.click(row(2, "up"));
  assert.deepEqual(await state(), {
    ids: ["2", "1", "3"],
    texts: ["Clean the windows", "Make the beds", "Restock the minibar"],
    server: [true, true, true],
    ticked: [true, false, false],
    left: "3",
    toggle: "Hide",
    lists: 1,
  });

  // An item edited under the same key: the row shows the new text and keeps its node and its
  // ticked box.
  await page.click(row(2, "flag"));
  assert.deepEqual(await state(), {
    ids: ["2", "1", "3"],
    texts: ["Urgent: Clean the windows", "Make the beds", "Restock the minibar"],
    server: [true, true, true],
    ticked: [true, false, false],
    left: "3",
    toggle: "Hide",
    lists: 1,
  });

  await page.click(row(1, "remove"));
  assert.deepEqual((await state()).ids, ["2", "3"]);
  assert.equal((await state()).left, "2");

  // A new row is created in the browser, and its buttons work.
  await page.fill('.checklist input[name="task"]', "Fold the towels");
  await page.click(".checklist button.add");
  let now = await state();
  assert.deepEqual(now.ids, ["2", "3", "4"]);
  assert.equal(now.texts[2], "Fold the towels");
  assert.deepEqual(now.server, [true, true, false]);
  await page.click(row(4, "up"));
  now = await state();
  assert.deepEqual(now.ids, ["2", "4", "3"]);
  assert.deepEqual(now.server, [true, false, true], "rows that did not move keep their nodes");
  assert.deepEqual(now.ticked, [true, false, false]);

  // Hiding removes the list; showing creates it again from the current tasks.
  await page.click(".checklist .toggle");
  now = await state();
  assert.equal(now.lists, 0);
  assert.equal(now.toggle, "Show");
  await page.click(".checklist .toggle");
  now = await state();
  assert.deepEqual(now.ids, ["2", "4", "3"]);
  assert.deepEqual(now.server, [false, false, false], "a list shown again is created anew");
  assert.equal(now.toggle, "Hide");

  // Events and reactive text inside created views still work, and keep working after more
  // hides and shows (the old listeners are gone, so each click acts once).
  for (let i = 0; i < 3; i++) {
    await page.click(".checklist .toggle");
    await page.click(".checklist .toggle");
  }
  await page.click(row(3, "up"));
  assert.deepEqual((await state()).ids, ["2", "3", "4"]);
  await page.click(row(2, "remove"));
  now = await state();
  assert.deepEqual(now.ids, ["3", "4"]);
  assert.equal(now.left, "2");

  assert.deepEqual(problems, []);
  console.log("list island: keyed rows and a part that hides and shows");
} finally {
  await browser.close();
}
