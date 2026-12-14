// Islands and form fields in a real browser, on /counter/fields: a textarea's text (#55), an
// input whose value goes away (#56), a cell in a table written without <tbody> (#57), a click
// on an SVG icon before its island has loaded (#54), and an island that recovers after the
// wasm failed to load once (#67). Run against a running hello server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node fields.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();

function watch(page) {
  const problems = [];
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  return problems;
}

try {
  // The Fields island: textarea, optional value and table cell.
  {
    const page = await browser.newPage();
    const problems = watch(page);
    await page.goto(`${base}/counter/fields`, { waitUntil: "networkidle" });
    // The textarea shows its text and nothing else: no hydration markers.
    assert.equal(await page.inputValue("textarea[name=draft]"), "First draft");
    // The island has started once the table cell reacts: the browser's own <tbody> is the one
    // the server wrote, so hydration finds the cell's markers.
    assert.equal(await page.evaluate(() => document.querySelector(".fields table").firstElementChild.tagName), "TBODY");
    await page.click(".fields .more");
    await page.click(".fields .more");
    assert.equal(await page.textContent(".fields .count"), "2");

    // A reactive textarea follows its signal, through its value.
    await page.click(".fields .redraft");
    assert.equal(await page.inputValue("textarea[name=draft]"), "Second draft");

    // Some, then typed over, then None: the field empties, as the value property says.
    assert.equal(await page.inputValue("input[name=nickname]"), "Bo");
    await page.click(".fields .set");
    assert.equal(await page.inputValue("input[name=nickname]"), "Ace");
    await page.fill("input[name=nickname]", "typed by hand");
    await page.click(".fields .unset");
    assert.equal(await page.inputValue("input[name=nickname]"), "");
    assert.equal(await page.evaluate(() => document.querySelector("input[name=nickname]").hasAttribute("value")), false);
    await page.click(".fields .set");
    assert.equal(await page.inputValue("input[name=nickname]"), "Ace");

    assert.deepEqual(problems, []);
    await page.close();
  }

  // A click straight on the SVG path inside the button, before the island loaded, counts once.
  {
    const page = await browser.newPage();
    const problems = watch(page);
    const wasm = [];
    page.on("request", (request) => request.url().endsWith(".wasm") && wasm.push(request.url()));
    await page.goto(`${base}/counter/fields`, { waitUntil: "networkidle" });
    await page.waitForTimeout(300);
    assert.equal(await page.textContent("#icon output"), "0");
    // Fields loads now, so the wasm may be in already; the IconCounter still waits for a touch.
    await page.evaluate(() =>
      document
        .querySelector("#icon path")
        .dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, composed: true })),
    );
    await page.waitForFunction(() => document.querySelector("#icon output").textContent === "1");
    await page.waitForTimeout(300);
    assert.equal(await page.textContent("#icon output"), "1", "the first click counted more than once");
    await page.click("#icon path");
    assert.equal(await page.textContent("#icon output"), "2");
    assert.ok(wasm.length <= 1);
    assert.deepEqual(problems, []);
    await page.close();
  }

  // The wasm fails to load once: the click is not swallowed for good, and the next
  // interaction loads it and works.
  {
    const page = await browser.newPage();
    const problems = watch(page);
    let failures = 0;
    let fetched = 0;
    await page.route(/\.wasm$/, (route) => {
      fetched += 1;
      if (failures === 0) {
        failures += 1;
        return route.abort("failed");
      }
      return route.continue();
    });
    await page.goto(`${base}/counter/lazy`, { waitUntil: "networkidle" });
    // The first click wakes the island; its wasm request fails.
    await page.click("#interaction button:nth-of-type(2)");
    await page.waitForTimeout(500);
    assert.equal(failures, 1);
    assert.equal(await page.textContent("#interaction output"), "0");
    // Move away and back, then click again: a new load, and this click counts.
    await page.mouse.move(0, 0);
    await page.click("#interaction button:nth-of-type(2)");
    await page.waitForFunction(() => document.querySelector("#interaction output").textContent === "1");
    assert.equal(fetched, 2);
    await page.click("#interaction button:nth-of-type(2)");
    assert.equal(await page.textContent("#interaction output"), "2");
    // The one failed load was reported, and nothing else went wrong.
    assert.ok(problems.length >= 1 && problems.every((p) => /islands did not load|wasm|Failed|failed|fetch/i.test(p)), problems.join("\n"));
    await page.close();
  }

  console.log("fields: textarea, optional value, table, SVG click and a failed load all work");
} finally {
  await browser.close();
}
