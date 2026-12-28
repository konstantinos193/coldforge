// npm components in a real browser, on /rooms/{id}: the Recharts occupancy chart (a
// `<JsIsland load="visible">`) shows the server's table until it nears the viewport, then
// mounts with Preact in its place, under the page's Content-Security-Policy, and its bars emit
// an event the page can listen to. With JavaScript off the table stays. After a form posted
// with `fetch` swaps the body, the new page's chart mounts too. Run against a running hello
// server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node chart.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();

async function open(options = {}) {
  // Short enough that the chart (about 390 px down) starts out of reach, past the 200 px margin.
  const context = await browser.newContext({ viewport: { width: 900, height: 150 }, ...options });
  const page = await context.newPage();
  const chunks = [];
  const problems = [];
  page.on("request", (request) => {
    if (request.url().includes("/_cf/js/chunk.")) chunks.push(request.url());
  });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  await page.goto(`${base}/rooms/1`, { waitUntil: "networkidle" });
  return { context, page, chunks, problems };
}

const mounted = (page) =>
  page.waitForSelector("cf-js-island.occupancy[data-cf-mounted] .recharts-bar-rectangle", {
    timeout: 10000,
  });

try {
  // Out of view: the server's table, and no component downloaded yet.
  {
    const { context, page, chunks, problems } = await open();
    await page.waitForTimeout(500);
    assert.deepEqual(chunks, [], "a chunk was fetched before the chart was near the viewport");
    assert.equal(await page.locator("cf-js-island.occupancy table tr").count(), 9);

    // Scrolled to: the chart replaces the table, with one bar per week.
    await page.evaluate(() => document.querySelector("cf-js-island.occupancy").scrollIntoView());
    await mounted(page);
    assert.equal(await page.locator("cf-js-island.occupancy table").count(), 0);
    assert.equal(await page.locator("cf-js-island.occupancy .recharts-bar-rectangle").count(), 8);
    assert.equal(
      await page.getAttribute("cf-js-island.occupancy figure", "aria-label"),
      "Occupancy of Garden room, by week",
    );
    assert.ok(chunks.length >= 2, `expected the component and Preact, got ${chunks}`);
    // The stylesheet the component imports came with it: a <figure> has a margin otherwise.
    assert.equal(
      await page.$eval("cf-js-island.occupancy figure", (el) => getComputedStyle(el).marginLeft),
      "0px",
    );
    assert.equal(chunks.filter((url) => url.endsWith(".css")).length, 1, `${chunks}`);
    // Preact stands in for React: React's own code was not bundled.
    const scripts = await Promise.all(chunks.map((url) => fetch(url).then((r) => r.text())));
    assert.ok(!scripts.some((js) => js.includes("react.production")), "React was bundled");

    // A bar emits `occupancy-week` from the island, bubbling to the document.
    const week = page.evaluate(
      () =>
        new Promise((done) =>
          document.addEventListener("occupancy-week", (event) => done(event.detail), { once: true }),
        ),
    );
    await page.locator("cf-js-island.occupancy .recharts-bar-rectangle").first().click();
    assert.deepEqual(await week, { week: "W1", percent: 80 });
    // The Rust island under the chart got it as a typed `PickedWeek` (`on_js_event`).
    await page.waitForFunction(
      () => document.querySelector(".week-picked")?.textContent === "W1: 80% booked.",
    );

    // Nothing was refused by the CSP, and nothing logged an error.
    assert.deepEqual(problems, []);
    await context.close();
  }

  // Without JavaScript: the table is the chart.
  {
    const { context, page } = await open({ javaScriptEnabled: false });
    assert.equal(await page.locator("cf-js-island.occupancy table tr").count(), 9);
    const cells = page.locator("cf-js-island.occupancy td");
    assert.deepEqual([await cells.nth(0).textContent(), await cells.nth(1).textContent()], ["W1", "80%"]);
    await context.close();
  }

  // A form posted with `fetch` swaps the body: the new page's chart mounts, the old one goes.
  {
    const { context, page, problems } = await open({ viewport: { width: 900, height: 2000 } });
    await mounted(page);
    await page.evaluate(() => (window.cfMarker = 1));
    // Past the browser's own checks, so the server answers with the errors.
    await page.evaluate(() => (document.querySelector("form[data-cf-form]").noValidate = true));
    await page.click("form[data-cf-form] button");
    await page.waitForSelector("form[data-cf-form] .error");
    assert.equal(await page.evaluate(() => window.cfMarker), 1, "the page reloaded");
    await mounted(page);
    assert.equal(await page.locator("cf-js-island.occupancy").count(), 1);
    assert.equal(
      await page.$eval("cf-js-island.occupancy figure", (el) => getComputedStyle(el).marginLeft),
      "0px",
      "the swap took the chart's stylesheet out",
    );
    // The form's answer is `422`, which the browser logs.
    assert.deepEqual(problems.filter((p) => !p.includes("status of 422")), []);
    await context.close();
  }

  console.log("chart: ok");
} finally {
  await browser.close();
}
