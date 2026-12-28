// Links fetched ahead of the click (speculation rules): the click is served from the page fetched
// before it, never shows a page from before a change, and never costs a visitor their notice.
// Run hello first, then: node links.mjs http://127.0.0.1:3000

import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.argv[2] ?? "http://127.0.0.1:3000";
const browser = await chromium.launch();

const visit = async (path) => {
  const context = await browser.newContext();
  const page = await context.newPage();
  const ahead = [];
  const cdp = await context.newCDPSession(page);
  await cdp.send("Preload.enable");
  cdp.on("Preload.prefetchStatusUpdated", (e) => ahead.push({ url: e.prefetchUrl, status: e.status }));
  await page.goto(base + path, { waitUntil: "networkidle" });
  return { context, page, ahead };
};
const until = async (test, what) => {
  for (let n = 0; n < 60; n++) {
    if (test()) return;
    await new Promise((done) => setTimeout(done, 50));
  }
  assert.fail(`no ${what}`);
};
const delivery = (page) => page.evaluate(() => performance.getEntriesByType("navigation")[0].deliveryType);
const link = (path) => `a[href="${path}"]`;

try {
  // The pointer rests on a link: the page is fetched, and the click opens that one.
  {
    const { context, page, ahead } = await visit("/");
    await page.hover(link("/rooms"));
    await until(() => ahead.some((p) => p.url.endsWith("/rooms") && p.status === "Ready"), "page fetched ahead");
    await Promise.all([page.waitForURL(`${base}/rooms`), page.click(link("/rooms"))]);
    assert.equal(await delivery(page), "navigational-prefetch");
    await context.close();
  }

  // A page fetched before a booking is not shown after it.
  {
    const { context, page, ahead } = await visit("/rooms/2");
    await page.hover(link("/rooms"));
    await until(() => ahead.some((p) => p.url.endsWith("/rooms") && p.status === "Ready"), "page fetched ahead");
    await page.mouse.move(0, 0);
    await page.fill("input[name=name]", "Ada");
    await page.fill("input[name=nights]", "3");
    await page.click("form button");
    await page.waitForSelector("p.notice");
    const asked = (await page.textContent("p.requests")).split(" ")[0];
    await Promise.all([page.waitForURL(`${base}/rooms`), page.click(link("/rooms"))]);
    assert.ok((await page.textContent(`li:has(${link("/rooms/2")})`)).includes(`${asked} asked`));
    await context.close();
  }

  // A notice waits for the next page: fetching one ahead does not use it up.
  {
    const { context, page, ahead } = await visit("/rooms/3");
    await page.fill("input[name=name]", "Grace");
    await page.fill("input[name=nights]", "2");
    await page.evaluate(async () => {
      const form = document.querySelector("form");
      await fetch(form.action, { method: "POST", body: new URLSearchParams(new FormData(form)), redirect: "manual" });
    });
    await page.hover(link("/rooms"));
    await until(() => ahead.some((p) => p.url.endsWith("/rooms") && p.status === "Failure"), "refused prefetch");
    await Promise.all([page.waitForURL(`${base}/rooms`), page.click(link("/rooms"))]);
    assert.notEqual(await delivery(page), "navigational-prefetch");
    assert.equal(await page.textContent("p.notice"), "Thanks Grace, we got your request.");
    await context.close();
  }

  console.log("links: opened from the page fetched ahead, never stale, no notice lost");
} finally {
  await browser.close();
}
