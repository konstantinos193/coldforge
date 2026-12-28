// An <ActionForm> on a page with an island posts with fetch, on /rooms/{id}: an invalid submit
// shows its errors and old input, a valid one lands on the redirect target with its notice, and
// neither loads a page (a marker set on `window` survives) or leaves the island behind. With
// JavaScript off the same form posts natively. Run against a fresh hello server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node enhanced-form.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();
const shown = (page, selector) => page.locator(selector).allTextContents();

try {
  {
    const context = await browser.newContext();
    const page = await context.newPage();
    const problems = [];
    const posts = [];
    page.on("console", (m) => {
      if (m.type() === "error" && !m.text().includes("422")) problems.push(m.text());
    });
    page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
    page.on("request", (r) => r.method() === "POST" && posts.push(r.url()));
    await page.goto(`${base}/rooms/1`, { waitUntil: "networkidle" });
    // The island has started once its button works.
    await page.click(".counter button:nth-of-type(2)");
    assert.equal(await page.textContent(".counter output"), "2");
    await page.evaluate(() => (window.marker = "still here"));

    // The browser checks first, by the rules on the form's struct: nothing is posted.
    await page.fill("input[name=name]", "Ada");
    await page.fill("input[name=nights]", "15");
    await page.click("form button");
    assert.equal(await page.evaluate(() => document.querySelector("form").checkValidity()), false);
    assert.equal(posts.length, 0);

    // Past it, the server answers the same.
    await page.evaluate(() => (document.querySelector("form").noValidate = true));
    // Invalid: errors and old input in place, the address unchanged, no page load, focus on
    // the first field with an error.
    await page.fill("input[name=name]", " ");
    await page.fill("input[name=nights]", "forty");
    await page.click("form button");
    await page.waitForSelector("p.error");
    assert.deepEqual(await shown(page, "p.error"), ["Tell us your name", "Choose from 1 to 14 nights"]);
    assert.equal(await page.inputValue("input[name=nights]"), "forty");
    assert.equal(page.url(), `${base}/rooms/1`);
    assert.equal(await page.evaluate(() => window.marker), "still here");
    assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("name")), "name");
    assert.equal(posts.length, 1);
    // The new page's island is running: the server rendered 1, a click makes it 2.
    assert.equal(await page.textContent(".counter output"), "1");
    await page.click(".counter button:nth-of-type(2)");
    assert.equal(await page.textContent(".counter output"), "2");

    // Valid: the redirect target with its notice, the marker kept. The form says the page to go
    // back to, so point it at another room to see the address follow the redirect.
    await page.fill("input[name=name]", "Ada");
    await page.fill("input[name=nights]", "3");
    await page.evaluate(() => (document.querySelector("input[name=_cf_page]").value = "/rooms/2"));
    await page.click("form button");
    await page.waitForSelector("p.notice");
    assert.equal(page.url(), `${base}/rooms/2`);
    assert.deepEqual(await shown(page, "p.notice"), ["Thanks Ada, we got your request."]);
    assert.equal(await page.evaluate(() => window.marker), "still here");
    assert.equal(await page.inputValue("input[name=name]"), "");
    await page.click(".counter button:nth-of-type(2)");
    assert.equal(await page.textContent(".counter output"), "2");
    assert.equal(posts.length, 2);

    // Back goes to the page before, loaded for real.
    await page.goBack();
    await page.waitForFunction(() => !window.marker);
    await page.waitForLoadState("networkidle");
    assert.equal(page.url(), `${base}/rooms/1`);
    assert.deepEqual(await shown(page, "p.error"), []);
    assert.deepEqual(problems, []);
    await context.close();
  }

  // JavaScript off: a plain form, sent back to its page when invalid.
  {
    const context = await browser.newContext({ javaScriptEnabled: false });
    const page = await context.newPage();
    await page.goto(`${base}/rooms/1`);
    await page.evaluate(() => (document.querySelector("form").noValidate = true));
    await page.fill("input[name=name]", " ");
    await page.fill("input[name=nights]", "forty");
    await Promise.all([page.waitForNavigation(), page.click("form button")]);
    assert.deepEqual(await shown(page, "p.error"), ["Tell us your name", "Choose from 1 to 14 nights"]);
    // Sent back to the page (post, redirect, get): the address is the page, not the action.
    assert.equal(page.url(), `${base}/rooms/1`);
    assert.equal(await page.inputValue("input[name=nights]"), "forty");
    await page.fill("input[name=name]", "Grace");
    await page.fill("input[name=nights]", "2");
    await Promise.all([page.waitForNavigation(), page.click("form button")]);
    assert.equal(page.url(), `${base}/rooms/1`);
    assert.deepEqual(await shown(page, "p.notice"), ["Thanks Grace, we got your request."]);
    await context.close();
  }

  console.log("enhanced form: posted with fetch, errors and redirects in place, native without JavaScript");
} finally {
  await browser.close();
}
