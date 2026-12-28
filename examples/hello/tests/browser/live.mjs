// <Live>: a form sent in one browser updates the list in another within a second, with no
// WebAssembly, and leaves alone what the other visitor is doing. Run against an app made by
// `coldforge new <name> --db sqlite` with coldforge's `redis` feature, twice, both with the same
// folder, COLDFORGE_SECRET and COLDFORGE_REDIS_URL (one instance alone works too):
//
//   node live.mjs http://127.0.0.1:3002 http://127.0.0.1:3003

import { chromium } from "playwright";
import assert from "node:assert/strict";

const [first = "http://127.0.0.1:3002", second = first] = process.argv.slice(2);
const browser = await chromium.launch();
const note = (n) => `note ${n} ${Date.now()} <b>`;

const visit = async (base, options = {}) => {
  const context = await browser.newContext(options);
  const page = await context.newPage();
  const problems = [];
  const fetched = [];
  page.on("console", (m) => m.type() === "error" && problems.push(m.text()));
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  page.on("request", (r) => fetched.push(r.url()));
  const listening = options.javaScriptEnabled === false ? undefined : page.waitForResponse(/_cf\/live\?/);
  await page.goto(base);
  await listening;
  return { context, page, problems, fetched };
};
const add = async (page, text) => {
  await page.fill("input[name=body]", text);
  await page.click("form button");
};
const shows = (page, text) =>
  page.waitForFunction((t) => [...document.querySelectorAll("cf-live li")].some((li) => li.textContent === t), text, {
    timeout: 5000,
  });

try {
  const ada = await visit(first);
  const bob = await visit(second);
  const still = await visit(second, { javaScriptEnabled: false });
  await bob.page.evaluate(() => (window.marker = "still here"));
  await bob.page.fill("input[name=body]", "half a thought");

  // Several in a row, each way, timed from the click to the other browser's list.
  const times = [];
  for (let n = 0; n < 5; n++) {
    const text = note(n);
    const start = performance.now();
    await Promise.all([shows(bob.page, text), add(ada.page, text)]);
    times.push(Math.round(performance.now() - start));
    await shows(ada.page, text);
  }
  assert.ok(Math.max(...times) < 1000, `slower than a second: ${times}`);
  assert.equal(await bob.page.evaluate(() => window.marker), "still here");
  assert.equal(await bob.page.inputValue("input[name=body]"), "half a thought");
  assert.equal(await bob.page.evaluate(() => document.activeElement?.getAttribute("name")), "body");
  const lists = await Promise.all([ada, bob].map((v) => v.page.locator("cf-live").innerHTML()));
  assert.equal(lists[0], lists[1]);

  // The other way round.
  const back = note("back");
  await Promise.all([shows(ada.page, back), add(bob.page, back)]);

  // Without JavaScript the page stays as it loaded, and shows the rest when opened again.
  assert.equal(await still.page.locator("li", { hasText: "back" }).count(), 0);
  await still.page.reload();
  assert.ok((await still.page.locator("li").allTextContents()).includes(back));

  // A change made while the page was away is there when it comes back: the stream was closed.
  await ada.context.setOffline(true);
  const missed = note("missed");
  await add(bob.page, missed);
  await shows(bob.page, missed);
  await ada.context.setOffline(false);
  await ada.page.reload();
  await shows(ada.page, missed);

  assert.deepEqual(bob.problems, []);
  assert.ok(![...ada.fetched, ...bob.fetched].some((url) => url.includes(".wasm")), "WebAssembly was loaded");
  console.log(`live: all checks passed (${times.join(", ")} ms from the click to the other browser)`);
} finally {
  await browser.close();
}
