// M3 acceptance in a real browser: the counter island on /counter hydrates the HTML the server
// sent, without replacing it, and its signals, memo, closures and reactive attribute follow the
// buttons. Run against a running hello server:
//
//   cargo run -p hello &
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node counter.mjs http://127.0.0.1:3000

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

  await page.goto(`${base}/counter`, { waitUntil: "networkidle" });
  // Tag the server's nodes: hydration must bind them, not render new ones.
  await page.evaluate(() => {
    document.querySelector(".counter output").dataset.server = "";
    document.querySelector(".counter p").dataset.server = "";
  });
  const state = () =>
    page.evaluate(() => ({
      count: document.querySelector(".counter output").textContent,
      line: document.querySelector(".counter p").textContent,
      resetDisabled: document.querySelector(".counter button:last-child").disabled,
      serverNodes: document.querySelectorAll(".counter [data-server]").length,
    }));
  const minus = ".counter button:nth-of-type(1)";
  const plus = ".counter button:nth-of-type(2)";
  const reset = ".counter button:last-child";

  assert.deepEqual(await state(), { count: "3", line: "Doubled: 6. ", resetDisabled: true, serverNodes: 2 });

  await page.click(plus);
  await page.click(plus);
  assert.deepEqual(await state(), { count: "5", line: "Doubled: 10. ", resetDisabled: false, serverNodes: 2 });

  // Below zero, a closure fills a part the server rendered empty.
  for (let i = 0; i < 6; i++) await page.click(minus);
  assert.deepEqual(await state(), { count: "-1", line: "Doubled: -2. Below zero.", resetDisabled: false, serverNodes: 2 });

  await page.click(reset);
  assert.deepEqual(await state(), { count: "3", line: "Doubled: 6. ", resetDisabled: true, serverNodes: 2 });

  assert.deepEqual(problems, []);
  console.log("counter island: hydrated and reactive");
} finally {
  await browser.close();
}
