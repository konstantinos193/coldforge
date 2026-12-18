// Two <ActionForm>s on one page, on /notes, posting with fetch: a second form submitted while
// the first is still sending is sent too (#66), a double click sends one post, and landing on
// a page with other stylesheets and metadata brings them, as a plain navigation would (#60).
// Run against a running hello server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node notes.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();

const head = (page) =>
  page.evaluate(() => ({
    title: document.title,
    description: document.querySelector('meta[name="description"]')?.content,
    stylesheets: [...document.querySelectorAll('link[rel="stylesheet"]')]
      .map((link) => new URL(link.href).pathname.replace(/\.[0-9a-f]{16}\./, "."))
      .filter((path) => !path.startsWith("/_cf/")),
    color: getComputedStyle(document.querySelector("h1")).color,
  }));

try {
  const page = await browser.newPage();
  const problems = [];
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  const posts = [];
  page.on("request", (r) => r.method() === "POST" && posts.push(r.postData() ?? ""));

  // Hold the newsletter's post until told to let it go.
  let release;
  const held = new Promise((resolve) => (release = resolve));
  await page.route("**/_cf/action/**", async (route) => {
    if ((route.request().postData() ?? "").includes("email=")) await held;
    await route.continue();
  });

  await page.goto(`${base}/notes`, { waitUntil: "networkidle" });
  // The island has started once its button works: the forms are enhanced.
  await page.click(".counter button:nth-of-type(2)");
  assert.equal(await page.textContent(".counter output"), "1");
  await page.evaluate(() => (window.marker = "still here"));
  assert.deepEqual(await head(page), {
    title: "Notes",
    description: "Notes and the newsletter",
    stylesheets: ["/notes.css"],
    color: "rgb(0, 0, 255)",
  });

  // The newsletter form is sending (held); a second click on it sends nothing more.
  await page.fill("input[name=email]", "ada@example.com");
  await page.click("button.subscribe");
  await page.waitForFunction(() => document.querySelector("button.subscribe").form.getAttribute("aria-busy") === "true");
  await page.click("button.subscribe");
  await page.waitForTimeout(200);
  assert.equal(posts.filter((body) => body.includes("email=")).length, 1, "a double click posted twice");

  // The other form still sends, and its answer is the page: the last form submitted wins.
  await page.fill("input[name=note]", "Buy towels");
  await page.click("button.add-note");
  await page.waitForURL(`${base}/notes/done`);
  await page.waitForSelector("p.notice");
  assert.equal(await page.textContent("p.notice"), "Added: Buy towels");
  assert.equal(await page.evaluate(() => window.marker), "still here", "the page loaded for real");

  // The new page's stylesheet and metadata came with it, and the old page's went.
  assert.deepEqual(await head(page), {
    title: "Note added",
    description: "Your note is saved",
    stylesheets: ["/done.css"],
    color: "rgb(0, 128, 0)",
  });

  // The held newsletter post now finishes; it does not take the page back.
  release();
  await page.waitForTimeout(500);
  assert.equal(page.url(), `${base}/notes/done`);
  assert.equal(await page.textContent("h1"), "Note added");
  assert.equal(posts.length, 2);

  assert.deepEqual(problems, []);
  console.log("notes: two forms post independently, and the page's head follows the redirect");
} finally {
  await browser.close();
}
