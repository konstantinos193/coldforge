// The booking island in a real browser, on /rooms/{id}/book: once started, "Ask" calls the
// server action without a page load; a click made before the island is ready is held and sent
// once; invalid input shows its errors in place; and with JavaScript off the same page is a plain
// form. Run against a fresh hello server (the counts start at zero):
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node booking.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();

const shown = (page, selector) =>
  page.locator(`${selector}:not([hidden])`).allTextContents();
const count = (page) => page.textContent("p.requests");

async function open(context, path) {
  const page = await context.newPage();
  const posts = [];
  const wasm = [];
  const problems = [];
  page.on("request", (request) => {
    if (request.method() === "POST" && request.url().includes("/_cf/action/")) {
      posts.push({ call: request.headers()["x-cf-call"] === "1", url: request.url() });
    }
    if (request.url().endsWith(".wasm")) wasm.push(request.url());
  });
  page.on("console", (m) => {
    // A failed call is logged by the browser as a resource error: the 422s here are expected.
    if (m.type() === "error" && !m.text().includes("422")) problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  await page.goto(`${base}${path}`, { waitUntil: "networkidle" });
  return { page, posts, wasm, problems };
}

try {
  // Hydrated, with the wasm slow to arrive: the visitor types and presses "Ask" before the
  // island has started. The click is held, replayed once it has, and sent as one call.
  {
    const context = await browser.newContext();
    // Hold the wasm back, so the click lands before the island is ready.
    await context.route("**/*.wasm", async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 800));
      await route.continue();
    });
    const { page, posts, wasm, problems } = await open(context, "/rooms/2/book");
    assert.deepEqual(wasm, [], "an interaction island loaded the wasm before any interaction");
    assert.equal(await count(page), "0 requests so far.");

    await page.fill("input[name=name]", "Ada");
    await page.fill("input[name=nights]", "3");
    await page.click("button");
    await page.waitForSelector("p.notice[role=status]:not([hidden])");
    await page.waitForTimeout(300);

    assert.deepEqual(await shown(page, "p.notice[role=status]"), [
      "Thanks Ada, we got your request.",
    ]);
    assert.equal(posts.length, 1, `expected one action POST, got ${JSON.stringify(posts)}`);
    assert.ok(posts[0].call, "the POST was a plain form submit, not the island's call");
    assert.equal(wasm.length, 1);
    assert.equal(page.url(), `${base}/rooms/2/book`);
    assert.equal(await count(page), "1 requests so far.");
    assert.deepEqual(await shown(page, "p.error"), []);

    // Invalid input: the errors appear by the fields, what was typed stays, the URL stays.
    await page.fill("input[name=name]", " ");
    await page.fill("input[name=nights]", "forty");
    await page.click("button");
    await page.waitForSelector("p.error:not([hidden])");
    assert.deepEqual(await shown(page, "p.error"), [
      "Tell us your name",
      "Choose from 1 to 14 nights",
    ]);
    assert.equal(await page.inputValue("input[name=nights]"), "forty");
    assert.equal(page.url(), `${base}/rooms/2/book`);
    assert.deepEqual(await shown(page, "p.notice[role=status]"), []);
    assert.equal(posts.length, 2);
    assert.equal(await count(page), "1 requests so far.");

    // The server agrees: one write for this room. The island showed the notice, so the next
    // page does not show it again.
    await page.reload({ waitUntil: "networkidle" });
    assert.equal(await count(page), "1 requests so far.");
    assert.deepEqual(await shown(page, "section > p.notice"), []);
    assert.deepEqual(problems, []);
    await context.close();
  }

  // JavaScript off: the same page posts as a plain form. Errors come back with the page and the
  // input kept; a valid request redirects back with the notice.
  {
    const context = await browser.newContext({ javaScriptEnabled: false });
    const { page, posts, wasm } = await open(context, "/rooms/3/book");
    await page.fill("input[name=name]", " ");
    await page.fill("input[name=nights]", "forty <2>");
    await Promise.all([page.waitForNavigation(), page.click("button")]);
    assert.deepEqual(await shown(page, "p.error"), [
      "Tell us your name",
      "Choose from 1 to 14 nights",
    ]);
    assert.equal(await page.inputValue("input[name=nights]"), "forty <2>");
    assert.equal(await count(page), "0 requests so far.");

    await page.fill("input[name=name]", "Grace");
    await page.fill("input[name=nights]", "2");
    await Promise.all([page.waitForNavigation(), page.click("button")]);
    assert.equal(page.url(), `${base}/rooms/3/book`);
    assert.deepEqual(await shown(page, "section > p.notice"), [
      "Thanks Grace, we got your request.",
    ]);
    assert.equal(await count(page), "1 requests so far.");
    assert.equal(posts.length, 2);
    assert.ok(posts.every((post) => !post.call));
    assert.deepEqual(wasm, []);
    await context.close();
  }

  console.log("booking island: one call per press, errors in place, a plain form without JavaScript");
} finally {
  await browser.close();
}
