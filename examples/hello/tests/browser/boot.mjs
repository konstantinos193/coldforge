// The islands script (crates/coldforge-router/src/boot.js) in a real browser, on pages served
// here, with a stand-in for the wasm whose loading can be slowed down or made to fail. It covers
// what the script does on its own: lazy starts, disposing islands a page swap removes, and
// enhanced `<ActionForm>` submission. Needs no server:
//
//   cd examples/hello/tests/browser && npm ci && npx playwright install chromium
//   node boot.mjs

import { chromium } from "playwright";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";

const boot = readFileSync(new URL("../../../../crates/coldforge-router/src/boot.js", import.meta.url), "utf8")
  .replace("__CF_ISLANDS__", "Probe: __cf_island_Probe")
  .replace("__CF_WASM_URL__", "/islands.wasm");
// What wasm-bindgen's glue would provide: `__wbg_init` and one export per island. The page sets
// `window.__cf_load` (`{ delay, fail }`) to shape the next loads; `__cf_log` records what ran.
const glue = `
const __wbg_init = async () => {
  const load = (window.__cf_load ??= {});
  window.__cf_log.loads++;
  await new Promise((done) => setTimeout(done, load.delay ?? 0));
  if (load.fail > 0) { load.fail--; throw new Error("wasm failed on purpose"); }
};
function __cf_island_Probe(element) {
  window.__cf_log.mounted.push(element.id);
  element.dataset.mounted = "yes";
  return () => window.__cf_log.disposed.push(element.id);
}
`;

// The badge `coldforge dev` puts on every page, with its server's events left out.
const dev = `<script>window.EventSource = class { addEventListener() {} };${readFileSync(
  new URL("../../../../crates/coldforge-server/src/dev_indicator.js", import.meta.url),
  "utf8",
).replace("__COLDFORGE_DEV_PORT__", "1")}</script>`;

const island = (id, load = "now", inner = "<p>island</p>") =>
  `<cf-island id="${id}" data-cf="Probe" data-props="{}"${load === "now" ? "" : ` data-load="${load}"`}>${inner}</cf-island>`;
const html = ({ head = "", body = "", lang = "" }) =>
  `<!DOCTYPE html><html${lang}><head><title>t</title>${head}<script type="module" src="/boot.js"></script></head><body>${body}</body></html>`;
const css = (name) => `<link rel="stylesheet" href="/${name}.css">`;
const form = (inner, attrs = "") =>
  `<form method="post" action="/save" data-cf-form ${attrs}>${inner}<button id="send">Send</button></form>`;

// Each case: the pages it serves (path to HTML), where POST /save leads, and a check.
const pages = new Map();
let destination = "/done";

const posts = [];
const server = createServer((request, response) => {
  const path = new URL(request.url, "http://x").pathname;
  const send = (type, body, status = 200) => {
    response.writeHead(status, { "content-type": type });
    response.end(body);
  };
  if (request.method === "POST") {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      posts.push({ path, body });
      response.writeHead(303, { location: destination });
      response.end();
    });
    return;
  }
  if (path === "/boot.js") return send("text/javascript", glue + boot);
  if (path === "/red.css") return send("text/css", "p { color: rgb(255, 0, 0) }");
  if (path === "/blue.css") return send("text/css", "p { color: rgb(0, 0, 255) }");
  if (pages.has(path)) return send("text/html", pages.get(path));
  send("text/plain", "not here", 404);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const origin = `http://127.0.0.1:${server.address().port}`;

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1000, height: 700 } });

const failed = [];
async function check(name, run) {
  try {
    await run();
  } catch (error) {
    failed.push(name);
    console.error(`case ${name}: ${error.message.split("\n")[0]}`);
    for (const page of context.pages()) await page.close();
  }
}

async function open(path, load = {}) {
  posts.length = 0;
  const page = await context.newPage();
  const problems = [];
  page.on("pageerror", (error) => problems.push(`page error: ${error.message}`));
  await page.addInitScript((load) => {
    window.__cf_load = load;
    window.__cf_log = { loads: 0, mounted: [], disposed: [] };
  }, load);
  await page.goto(origin + path);
  // A marker that a real navigation would lose.
  await page.evaluate(() => (window.__cf_same_document = true));
  return { page, problems, log: () => page.evaluate(() => window.__cf_log) };
}
const sameDocument = (page) => page.evaluate(() => window.__cf_same_document === true);

try {
  // #84: both pages share red.css and blue.css, in opposite orders. The destination's order
  // decides the cascade, as a native load of it would.
  await check("#84 stylesheet order", async () => {
    pages.set("/order", html({ head: css("red") + css("blue"), body: form("<p id=t>text</p>") }));
    pages.set("/done", html({ head: css("blue") + css("red"), body: "<p id=t>done</p>" }));
    destination = "/done";
    const { page, problems } = await open("/order");
    const color = () => page.evaluate(() => getComputedStyle(document.getElementById("t")).color);
    assert.equal(await color(), "rgb(0, 0, 255)");
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "done");
    assert.ok(await sameDocument(page), "the form was not enhanced");
    assert.equal(await color(), "rgb(255, 0, 0)", "the old stylesheet order still applies");
    const hrefs = await page.evaluate(() =>
      [...document.querySelectorAll('link[rel="stylesheet"]')].map((l) => l.getAttribute("href")),
    );
    assert.deepEqual(hrefs, ["/blue.css", "/red.css"]);
    assert.deepEqual(problems, []);
    await page.close();
  });

  // #85: fields named `action` and `enctype` do not change where or how the form posts.
  await check("#85 field named action", async () => {
    pages.set(
      "/named",
      html({ body: form('<input name="action" value="a"><input name="enctype" value="b"><input name="matches" value="c">') }),
    );
    pages.set("/done", html({ body: "<p id=t>done</p>" }));
    const { page, problems } = await open("/named");
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "done");
    assert.ok(await sameDocument(page), "the form was not enhanced");
    assert.equal(page.url(), `${origin}/done`);
    assert.equal(posts.length, 1);
    assert.equal(posts[0].path, "/save");
    assert.equal(posts[0].body, "action=a&enctype=b&matches=c");
    assert.deepEqual(problems, []);
    await page.close();
  });

  // #97: the destination's lang and dir replace the page's, and go when it has none.
  await check("#97 lang and dir", async () => {
    pages.set("/lang", html({ lang: ' lang="en" dir="ltr"', body: form("") }));
    pages.set("/ar", html({ lang: ' lang="ar" dir="rtl"', body: form("<p id=t>ar</p>") }));
    pages.set("/plain", html({ body: "<p id=t>plain</p>" }));
    const root = (page) =>
      page.evaluate(() => [document.documentElement.getAttribute("lang"), document.documentElement.getAttribute("dir")]);
    destination = "/ar";
    const { page, problems } = await open("/lang");
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "ar");
    assert.ok(await sameDocument(page));
    assert.deepEqual(await root(page), ["ar", "rtl"]);
    destination = "/plain";
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "plain");
    assert.ok(await sameDocument(page));
    assert.deepEqual(await root(page), [null, null]);
    assert.deepEqual(problems, []);
    await page.close();
  });

  // #98: a form with `target="_blank"`, or sent by a button with `formtarget="_blank"`, opens in
  // a new tab as without the script, and this page stays.
  await check("#98 target and formtarget", async () => {
    for (const [name, body] of [
      ["target", form("", 'target="_blank"')],
      ["formtarget", form('<button id="other" formtarget="_blank">Other</button>')],
    ]) {
      pages.set("/tab", html({ body: `<p id=t>start</p>${body}` }));
      pages.set("/done", html({ body: "<p id=t>done</p>" }));
      destination = "/done";
      const { page, problems } = await open("/tab");
      const opened = context.waitForEvent("page");
      await page.click(name === "target" ? "#send" : "#other");
      const tab = await opened;
      await tab.waitForLoadState();
      assert.equal(tab.url(), `${origin}/done`, `${name}: the new tab is not the destination`);
      assert.equal(await page.textContent("#t"), "start", `${name}: this page was replaced`);
      assert.ok(await sameDocument(page));
      assert.deepEqual(problems, []);
      await tab.close();
      await page.close();
    }
  });

  // #93: Ctrl-click (or Cmd-click) on a link in an island that is still loading opens a new tab,
  // and this page stays where it is.
  await check("#93 modified link click", async () => {
    pages.set("/ctrl", html({ body: island("i", "interaction", '<a id="link" href="/done">go</a>') }));
    pages.set("/done", html({ body: "<p id=t>done</p>" }));
    const { page, problems } = await open("/ctrl", { delay: 1000 });
    const opened = context.waitForEvent("page");
    await page.click("#link", { modifiers: ["ControlOrMeta"] });
    const tab = await opened;
    await tab.waitForLoadState();
    assert.equal(tab.url(), `${origin}/done`);
    await page.waitForTimeout(1300);
    assert.equal(page.url(), `${origin}/ctrl`, "the link opened in this tab");
    assert.ok(await sameDocument(page));
    assert.equal(context.pages().length, 2);
    // The island still starts, and a plain click on it is replayed as before.
    await page.waitForFunction(() => document.getElementById("i").dataset.mounted === "yes");
    assert.deepEqual(problems, []);
    await tab.close();
    await page.close();
  });

  // An unmodified click while loading is still held back and replayed once the island runs.
  await check("plain click replay", async () => {
    pages.set("/plain-click", html({ body: island("i", "interaction", '<a id="link" href="/done">go</a>') }));
    pages.set("/done", html({ body: "<p id=t>done</p>" }));
    const { page, problems, log } = await open("/plain-click", { delay: 300 });
    await page.click("#link");
    await page.waitForURL(`${origin}/done`);
    assert.deepEqual(problems, []);
    await page.close();
    void log;
  });

  // #92: a visible island whose load fails starts when the wasm loads for another island...
  await check("#92 retry after another island loads", async () => {
    pages.set(
      "/retry",
      html({ body: island("seen", "visible") + island("touch", "interaction", '<button id="b">b</button>') }),
    );
    const { page, log } = await open("/retry", { fail: 1 });
    await page.waitForFunction(() => window.__cf_log.loads === 1);
    await page.waitForTimeout(200);
    assert.deepEqual((await log()).mounted, [], "an island started although the load failed");
    await page.hover("#b");
    await page.waitForFunction(() => window.__cf_log.mounted.length === 2);
    assert.deepEqual((await log()).mounted.sort(), ["seen", "touch"]);
    await page.close();
  });

  // ...and on its own, when it comes into view again.
  await check("#92 retry when shown again", async () => {
    pages.set("/reshow", html({ body: island("seen", "visible") + '<div style="height: 3000px"></div>' }));
    const { page, log } = await open("/reshow", { fail: 1 });
    await page.waitForFunction(() => window.__cf_log.loads === 1);
    await page.waitForTimeout(300);
    // Still in view, after a failure: no loop of retries.
    assert.equal((await log()).loads, 1, "a failed visible island retried while in view");
    await page.evaluate(() => scrollTo(0, 2500));
    await page.waitForTimeout(300);
    await page.evaluate(() => scrollTo(0, 0));
    await page.waitForFunction(() => window.__cf_log.mounted.length === 1);
    assert.equal((await log()).loads, 2);
    await page.close();
  });

  // #89: a page swap disposes the islands it removes, once each, and starts the new page's.
  await check("#89 dispose removed islands", async () => {
    pages.set("/islands", html({ body: island("a") + island("b") + form("") }));
    pages.set("/one", html({ body: island("c") + form("<p id=t>one</p>") }));
    pages.set("/none", html({ body: "<p id=t>none</p>" }));
    const { page, problems, log } = await open("/islands");
    await page.waitForFunction(() => window.__cf_log.mounted.length === 2);
    destination = "/one";
    await page.click("#send");
    await page.waitForFunction(() => window.__cf_log.mounted.length === 3);
    let seen = await log();
    assert.deepEqual(seen.disposed.sort(), ["a", "b"]);
    assert.deepEqual(seen.mounted, ["a", "b", "c"]);
    destination = "/none";
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "none");
    seen = await log();
    assert.deepEqual(seen.disposed.sort(), ["a", "b", "c"]);
    assert.ok(await sameDocument(page));
    assert.deepEqual(problems, []);
    await page.close();
  });

  // A form submitted without a submitter (`requestSubmit()`, implicit submission) is enhanced
  // with its own action.
  await check("no submitter", async () => {
    pages.set("/bare", html({ body: '<form method="post" action="/save" data-cf-form><input name="q" value="x"></form>' }));
    pages.set("/done", html({ body: "<p id=t>done</p>" }));
    destination = "/done";
    const { page, problems } = await open("/bare");
    await page.evaluate(() => document.querySelector("form").requestSubmit());
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "done");
    assert.ok(await sameDocument(page), "the form was not enhanced");
    assert.deepEqual(posts, [{ path: "/save", body: "q=x" }]);
    assert.deepEqual(problems, []);
    await page.close();
  });

  // `enhance={false}` leaves out `data-cf-form`: the browser posts the form and loads the page.
  await check("a form that opted out", async () => {
    pages.set("/plain", html({ body: '<form method="post" action="/save"><input name="q" value="x"><button id="send">Send</button></form>' }));
    pages.set("/done", html({ body: "<p id=t>done</p>" }));
    destination = "/done";
    const { page, problems } = await open("/plain");
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "done");
    assert.ok(!(await sameDocument(page)), "the form was enhanced");
    assert.deepEqual(posts, [{ path: "/save", body: "q=x" }]);
    assert.deepEqual(problems, []);
    await page.close();
  });

  // An island a page swap removes while the wasm is still loading never starts.
  await check("#89 removed while loading", async () => {
    pages.set("/slow", html({ body: island("gone") + form("") }));
    pages.set("/done", html({ body: "<p id=t>done</p>" }));
    destination = "/done";
    const { page, problems, log } = await open("/slow", { delay: 800 });
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "done");
    await page.waitForFunction(() => window.__cf_log.loads === 1);
    await page.waitForTimeout(1200);
    const seen = await log();
    assert.deepEqual(seen.mounted, [], "a removed island started");
    assert.deepEqual(problems, []);
    await page.close();
  });

  // #127: what shows of an island may be past elements without a box: a `display: contents`
  // wrapper, or an island at its root. It is watched there: started in view, and only then.
  await check("#127 visible island without a box at its root", async () => {
    const wrapped = '<div style="display: contents"><div style="display: contents"><p>deep</p></div></div>';
    const nested = '<cf-island style="display: contents" data-cf="Probe" data-props="{}"><p>nested</p></cf-island>';
    pages.set(
      "/contents",
      html({
        body:
          island("near", "visible", wrapped) +
          '<div style="height: 3000px"></div>' +
          island("far", "visible", wrapped) +
          island("nested", "visible", nested),
      }),
    );
    const { page, problems, log } = await open("/contents");
    await page.waitForFunction(() => window.__cf_log.mounted.length > 0, null, { timeout: 5000 });
    await page.waitForTimeout(300);
    assert.deepEqual((await log()).mounted, ["near"], "an island out of view started");
    await page.evaluate(() => scrollTo(0, 3000));
    await page.waitForFunction(() => window.__cf_log.mounted.length === 3, null, { timeout: 5000 });
    assert.deepEqual((await log()).mounted.sort(), ["far", "near", "nested"]);
    assert.deepEqual(problems, []);
    await page.close();
  });

  // ...one with only text there has nothing to watch, and starts at once...
  await check("#127 visible island with nothing to watch", async () => {
    pages.set("/text", html({ body: island("text", "visible", '<span style="display: contents">text</span>') }));
    const { page, problems } = await open("/text");
    await page.waitForFunction(() => window.__cf_log.mounted.length === 1, null, { timeout: 5000 });
    assert.deepEqual(problems, []);
    await page.close();
  });

  // ...and after a failed load it tries again when it is shown again.
  await check("#127 retry of an island without a box", async () => {
    pages.set(
      "/contents-retry",
      html({
        body:
          island("seen", "visible", '<div style="display: contents"><p>deep</p></div>') +
          '<div style="height: 3000px"></div>',
      }),
    );
    const { page, log } = await open("/contents-retry", { fail: 1 });
    await page.waitForFunction(() => window.__cf_log.loads === 1, null, { timeout: 5000 });
    await page.waitForTimeout(300);
    assert.equal((await log()).loads, 1, "it retried while in view");
    await page.evaluate(() => scrollTo(0, 2500));
    await page.waitForTimeout(300);
    await page.evaluate(() => scrollTo(0, 0));
    await page.waitForFunction(() => window.__cf_log.mounted.length === 1, null, { timeout: 5000 });
    await page.close();
  });

  // #128: the app's own templates stay, though their ids begin as those of `<Await>` blocks do.
  await check("#128 a template of the app's", async () => {
    pages.set("/templates", html({ body: form("") }));
    pages.set(
      "/done",
      html({
        body:
          '<template id="cf-report"><i>report</i></template><template id="cf-r1x"><i>x</i></template>' +
          '<template id="cf-a0"></template><p>waiting</p><!--/cf-a0-->' +
          '<template id="cf-r0"><p id=t>block</p></template>',
      }),
    );
    destination = "/done";
    const { page, problems } = await open("/templates");
    await page.click("#send");
    await page.waitForFunction(() => document.getElementById("t")?.textContent === "block", null, { timeout: 5000 });
    assert.ok(await sameDocument(page), "the form was not enhanced");
    const seen = await page.evaluate(() => ({
      templates: [...document.querySelectorAll("template")].map((el) => [el.id, el.innerHTML]),
      paragraphs: [...document.querySelectorAll("p")].map((el) => el.textContent),
    }));
    assert.deepEqual(seen, {
      templates: [["cf-report", "<i>report</i>"], ["cf-r1x", "<i>x</i>"]],
      paragraphs: ["block"],
    });
    assert.deepEqual(problems, []);
    await page.close();
  });

  // #131: the badge of `coldforge dev` survives the page swaps of enhanced forms, the same one.
  await check("#131 the dev indicator stays", async () => {
    pages.set("/dev", html({ body: form("") + dev }));
    const { page, problems } = await open("/dev");
    const badges = () =>
      page.evaluate(() =>
        [...document.querySelectorAll("coldforge-dev")].map(
          (el) => el === window.__badge && el.shadowRoot.querySelector(".badge") !== null,
        ),
      );
    await page.evaluate(() => (window.__badge = document.querySelector("coldforge-dev")));
    assert.deepEqual(await badges(), [true]);
    for (const step of ["one", "two", "three"]) {
      pages.set("/done", html({ body: form(`<p id=t>${step}</p>`) + dev }));
      destination = "/done";
      await page.click("#send");
      await page.waitForFunction((step) => document.getElementById("t")?.textContent === step, step, { timeout: 5000 });
      assert.ok(await sameDocument(page), "the form was not enhanced");
      assert.deepEqual(await badges(), [true], step);
    }
    assert.deepEqual(problems, []);
    await page.close();
  });

  if (failed.length) {
    process.exitCode = 1;
    console.error(`boot: ${failed.length} failed`);
  } else console.log("boot: all checks passed");
} finally {
  await browser.close();
  server.close();
}
