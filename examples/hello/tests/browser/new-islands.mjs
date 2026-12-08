// `coldforge new --islands` in a real browser: the counter on the generated project's home page
// hydrates the HTML the server sent, and its buttons work. It lives here to share this folder's
// Playwright install. Run against the generated app, built and running:
//
//   coldforge new target/islands-app --islands --coldforge-path crates/coldforge
//   cd target/islands-app && cargo build --release && PORT=3001 ./target/release/islands-app &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node new-islands.mjs http://127.0.0.1:3001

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
  const wasm = [];
  page.on("response", (response) => {
    if (response.url().endsWith(".wasm")) wasm.push(response.status());
  });

  await page.goto(base, { waitUntil: "networkidle" });
  assert.match(await page.textContent("h1"), /^Welcome to /);
  assert.deepEqual(wasm, [200], "the page fetches its islands' WebAssembly once");

  // Tag the server's node: hydration must bind it, not render a new one.
  await page.evaluate(() => {
    document.querySelector(".counter output").dataset.server = "";
  });
  const state = () =>
    page.evaluate(() => ({
      count: document.querySelector(".counter output").textContent,
      serverNode: document.querySelector(".counter output").hasAttribute("data-server"),
    }));
  assert.deepEqual(await state(), { count: "0", serverNode: true });

  const minus = ".counter button:nth-of-type(1)";
  const plus = ".counter button:nth-of-type(2)";
  await page.click(plus);
  await page.click(plus);
  assert.deepEqual(await state(), { count: "2", serverNode: true });
  for (let i = 0; i < 3; i++) await page.click(minus);
  assert.deepEqual(await state(), { count: "-1", serverNode: true });

  assert.deepEqual(problems, [], "no console errors or warnings");
  console.log("ok: coldforge new --islands hydrates its counter");
} finally {
  await browser.close();
}
