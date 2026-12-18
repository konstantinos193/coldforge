// `coldforge new --js` in a real browser: the generated home page shows the server's fallback,
// then the Preact component in `js/Hello.jsx` mounts over it and its button works. It lives here
// to share this folder's Playwright install. Run against the generated app, built and running:
//
//   coldforge new target/js-app --islands --js --coldforge-path crates/coldforge
//   cd target/js-app && npm install && cargo build --release && PORT=3001 ./target/release/js-app &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node new-js.mjs http://127.0.0.1:3001

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3001";
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  const problems = [];
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") problems.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));

  await page.goto(base, { waitUntil: "networkidle" });
  await page.waitForSelector("cf-js-island[data-cf-mounted] .hello button");
  const button = "cf-js-island .hello button";
  assert.equal(await page.textContent(button), "Wave back (0)");
  await page.click(button);
  await page.click(button);
  assert.equal(await page.textContent(button), "Wave back (2)");
  assert.match(await page.textContent("cf-js-island .hello"), /^Hello from npm, /);

  // Without JavaScript the server's fallback is the greeting.
  const plain = await browser.newPage({ javaScriptEnabled: false });
  await plain.goto(base);
  assert.match(await plain.textContent("cf-js-island .hello"), /^Hello from npm, .*!$/);
  assert.equal(await plain.locator("cf-js-island button").count(), 0);

  assert.deepEqual(problems, [], "no console errors or warnings");
  console.log("ok: coldforge new --js mounts its component");
} finally {
  await browser.close();
}
