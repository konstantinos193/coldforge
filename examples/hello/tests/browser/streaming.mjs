// `<Await>` in a real browser, on /rooms/3: the page shows "Checking availability..." first,
// then the block replaces it in place, without a reload, with nothing left of the placeholder;
// the island on the same page still hydrates. The availability is then cached, so the next visit
// has it in place at once, and a booking revalidates it. Run against a freshly started hello
// server (the availability stays cached for a minute):
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node streaming.mjs http://127.0.0.1:3000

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

  // The fallback is on screen while the response is still open.
  await page.goto(`${base}/rooms/3`, { waitUntil: "commit" });
  await page.waitForSelector("p.availability");
  assert.equal(await page.textContent("p.availability"), "Checking availability...");

  // Then the block takes its place: one paragraph, in the same spot, and no leftovers.
  await page.waitForFunction(() =>
    document.querySelector("p.availability")?.textContent.includes("nights free"),
  );
  assert.equal(await page.locator("p.availability").count(), 1);
  const nights = await page.textContent("p.availability");
  assert.match(nights, /^\d+ of 30 nights free\.$/);
  const free = Number(nights.split(" ")[0]);
  const previous = await page.evaluate(
    () => document.querySelector("p.availability").previousElementSibling.textContent,
  );
  assert.equal(previous, "This month");
  assert.equal(await page.locator('template[id^="cf-"]').count(), 0);

  // Cached now: the next visit has it in place from the first byte, with no fallback.
  await page.goto(`${base}/rooms/3`, { waitUntil: "commit" });
  await page.waitForSelector("p.availability");
  assert.equal(await page.textContent("p.availability"), nights);

  // The counter island on the page still works.
  await page.waitForLoadState("networkidle");
  await page.click(".counter button:nth-of-type(2)");
  assert.equal(await page.textContent(".counter output"), "2");
  assert.deepEqual(problems, []);

  // With an enhanced form post the page comes back over fetch: its block is put in place too.
  await page.fill('input[name="name"]', "Ada");
  await page.fill('input[name="nights"]', "3");
  await page.click("form[data-cf-form] button");
  await page.waitForFunction(
    (left) => document.querySelector("p.availability")?.textContent.startsWith(`${left} of 30`),
    Math.max(free - 3, 0),
  );
  assert.equal(await page.locator('template[id^="cf-"]').count(), 0);
  assert.deepEqual(problems, []);
  console.log("streaming: ok");
} finally {
  await browser.close();
}
