// Lazy islands in a real browser, on /counter/lazy: the page fetches no WebAssembly until an
// island needs it; "interaction" starts on the first touch and replays the click that woke it;
// "visible" starts only once it scrolls near the viewport. Run against a running hello server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node lazy.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();

async function open() {
  const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  const wasm = [];
  const problems = [];
  page.on("request", (request) => {
    if (request.url().endsWith(".wasm")) wasm.push(request.url());
  });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  await page.goto(`${base}/counter/lazy`, { waitUntil: "networkidle" });
  await page.waitForTimeout(500);
  const count = (section) => page.textContent(`#${section} output`);
  // A click straight on the element, without moving the pointer or scrolling.
  const press = (section) =>
    page.evaluate((s) => document.querySelector(`#${s} button:nth-of-type(2)`).click(), section);
  return { page, wasm, problems, count, press };
}

try {
  // Nothing is due yet: no wasm, and neither counter reacts.
  {
    const { page, wasm, problems, count, press } = await open();
    assert.deepEqual(wasm, [], "the wasm was fetched before any island needed it");
    await press("visible");
    await page.waitForTimeout(300);
    assert.equal(await count("visible"), "10");
    assert.deepEqual(wasm, []);
    assert.deepEqual(problems, []);
    await page.close();
  }

  // "interaction": a real click (pointer over, then click) loads the wasm, and the click that
  // arrived before the island was ready is replayed: one press, one step.
  {
    const { page, wasm, problems, count, press } = await open();
    await page.click("#interaction button:nth-of-type(2)");
    await page.waitForFunction(() => document.querySelector("#interaction output").textContent === "1");
    await page.waitForTimeout(300);
    assert.equal(await count("interaction"), "1", "the first click counted more than once");
    assert.equal(wasm.length, 1);
    await page.click("#interaction button:nth-of-type(2)");
    assert.equal(await count("interaction"), "2");
    // The wasm is in, but the island further down has not been seen, so it stays static.
    await press("visible");
    await page.waitForTimeout(300);
    assert.equal(await count("visible"), "10");
    assert.deepEqual(problems, []);
    await page.close();
  }

  // "visible": scrolling to it starts it.
  {
    const { page, wasm, problems, count } = await open();
    await page.evaluate(() => document.querySelector("#visible").scrollIntoView());
    await page.waitForFunction(() => performance.getEntriesByType("resource").some((r) => r.name.endsWith(".wasm")));
    // page.click retries until the counter reacts, so wait for the island to bind first.
    await page.waitForTimeout(500);
    await page.click("#visible button:nth-of-type(2)");
    assert.equal(await count("visible"), "11");
    assert.equal(wasm.length, 1);
    // The interaction island was never touched.
    assert.equal(await count("interaction"), "0");
    assert.deepEqual(problems, []);
    await page.close();
  }

  // "idle": starts after the page has loaded, with no interaction at all.
  {
    const page = await browser.newPage();
    const wasm = [];
    page.on("request", (request) => {
      if (request.url().endsWith(".wasm")) wasm.push(request.url());
    });
    await page.goto(`${base}/counter/idle`, { waitUntil: "load" });
    await page.waitForFunction(() => performance.getEntriesByType("resource").some((r) => r.name.endsWith(".wasm")), null, { timeout: 5000 });
    await page.waitForTimeout(300);
    await page.evaluate(() => document.querySelector("#idle button:nth-of-type(2)").click());
    assert.equal(await page.textContent("#idle output"), "6");
    assert.equal(wasm.length, 1);
    await page.close();
  }

  console.log("lazy islands: nothing loads early, interaction replays its click, visible waits, idle starts alone");
} finally {
  await browser.close();
}
