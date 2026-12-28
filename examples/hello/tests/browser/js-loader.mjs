// The npm components' loader (crates/coldforge-bridge/src/loader.js) in a real browser, with the
// two runtimes Coldforge generates for it: every case runs with Preact and with React. It covers
// what the loader does when things go wrong or meet each other: failed loads and renders,
// components inside another's fallback, and stylesheets. The bundle is made here with hello's
// esbuild, as `coldforge-bridge` makes it (whose own tests cover that part). Needs no server:
//
//   cd examples/hello && npm ci
//   cd tests/browser && npm ci && npx playwright install chromium
//   node js-loader.mjs [preact|react]

import { chromium } from "playwright";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { fileURLToPath } from "node:url";
import { build } from "../../node_modules/esbuild/lib/main.js";

const bridge = new URL("../../../../crates/coldforge-bridge/src/", import.meta.url);
const read = (file) => readFileSync(new URL(file, bridge), "utf8");
const hello = fileURLToPath(new URL("../..", import.meta.url));

// Each logs its mounts and unmounts with the text it was given.
const COMPONENTS = `
import { useEffect, useLayoutEffect, useState } from "react";
const useLog = (text) => useEffect(() => {
  window.__log.mounted.push(text);
  return () => window.__log.unmounted.push(text);
}, []);
export function Plain({ text }) {
  useLog(text);
  const [count, set] = useState(0);
  return <button class="plain" className="plain" onClick={() => set(count + 1)}>{text} {count}</button>;
}
export function Throws({ text }) {
  useLog(text);
  window.__log.renders = (window.__log.renders ?? 0) + 1;
  if (window.__broken) throw new Error("render failed on purpose");
  return <p class="ok" className="ok">{text}</p>;
}
export function DeepThrows({ text }) {
  return <section><b>before</b><Throws text={text} /></section>;
}
export function Emits({ text, emit }) {
  useLog(text);
  return <button onClick={() => emit("picked", { text })}>{text}</button>;
}
export function LayoutThrows({ text }) {
  useLayoutEffect(() => { if (window.__broken) throw new Error("layout effect failed on purpose"); }, []);
  return <p class="ok" className="ok">{text}</p>;
}
`;

// A package published as CommonJS, as many are, compiled from a module with two exports.
const COMMONJS = `
const { createElement } = require("react");
exports.__esModule = true;
exports.Named = ({ text }) => createElement("b", null, "named " + text);
exports.default = ({ text }) => createElement("b", null, "default " + text);
`;

// Which stylesheets each component has. Both have the shared one's rules; \`Special\` overrides
// them, and \`Common\` is only them.
const CSS = {
  of: { Special: ["special.css"], Common: ["common.css"], Lost: ["lost.css"] },
  order: ["common.css", "lost.css", "special.css"],
};
const SHEETS = {
  "/js/common.css": ".plain{color:rgb(255, 0, 0)}",
  "/js/special.css": ".plain{color:rgb(255, 0, 0)}.plain{color:rgb(0, 0, 255)}",
  "/js/lost.css": ".plain{color:rgb(0, 128, 0)}",
};

async function bundle(framework) {
  const names = ["Plain", "Throws", "DeepThrows", "LayoutThrows", "Emits"];
  const table = names.map((name) => `${name}: () => import("components").then((m) => __cf_export(m, "${name}"))`);
  for (const name of ["Special", "Common", "Lost"])
    table.push(`${name}: () => import("components").then((m) => __cf_export(m, "Plain"))`);
  table.push('CommonNamed: () => import("commonjs").then((m) => __cf_export(m, "Named"))');
  table.push('CommonDefault: () => import("commonjs").then((m) => __cf_export(m, "default"))');
  const source = read("loader.js")
    .replace("__CF_JS_ISLANDS__", table.join(","))
    .replace("__CF_FRAMEWORK__", read(`${framework}.js`).trimEnd())
    .replace("__CF_JS_CSS__", JSON.stringify(CSS));
  const preact = framework === "preact";
  const { outputFiles } = await build({
    stdin: { contents: source, resolveDir: hello },
    bundle: true,
    splitting: true,
    format: "esm",
    target: "es2020",
    write: false,
    outdir: "/js",
    entryNames: "loader",
    chunkNames: "[name].[hash]",
    jsx: "automatic",
    jsxImportSource: framework,
    alias: preact
      ? {
          react: "preact/compat",
          "react-dom": "preact/compat",
          "react/jsx-runtime": "preact/jsx-runtime",
        }
      : {},
    define: { "process.env.NODE_ENV": '"production"' },
    plugins: [
      {
        name: "components",
        setup(b) {
          b.onResolve({ filter: /^(components|commonjs)$/ }, ({ path }) => ({
            path,
            namespace: "test",
          }));
          b.onLoad({ filter: /.*/, namespace: "test" }, ({ path }) => ({
            contents: path === "commonjs" ? COMMONJS : COMPONENTS,
            loader: "jsx",
            resolveDir: hello,
          }));
        },
      },
    ],
  });
  return new Map(
    outputFiles.map((file) => [`/js/${file.path.replaceAll("\\", "/").split("/").pop()}`, file.text]),
  );
}

const island = (id, name, load = "now", fallback = `<i>${id} fallback</i>`) =>
  `<cf-js-island id="${id}" style="display:block" data-cf-js="${name}" data-props='{"text":"${id}"}'${
    load === "now" ? "" : ` data-load="${load}"`
  }>${fallback}</cf-js-island>`;

let body = "";
let files = new Map();
const server = createServer((request, response) => {
  const path = new URL(request.url, "http://x").pathname;
  const send = (type, text, status = 200) => {
    response.writeHead(status, { "content-type": type });
    response.end(text);
  };
  if (path === "/")
    return send(
      "text/html",
      `<!DOCTYPE html><title>t</title><script>window.__log = { mounted: [], unmounted: [] };</script>
       <script type="module" src="/js/loader.js"></script><body>${body}</body>`,
    );
  if (files.has(path)) return send("text/javascript", files.get(path));
  if (SHEETS[path]) return send("text/css", SHEETS[path]);
  send("text/plain", "not found", 404);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const origin = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch();

/** Open the page `html`; `before` sets it up, before its scripts run. */
async function open(html, before = async () => {}) {
  body = html;
  const page = await browser.newPage({ viewport: { width: 800, height: 400 } });
  const problems = [];
  page.on("pageerror", (error) => problems.push(error.message));
  if (process.env.VERBOSE) page.on("console", (message) => console.log(message.text()));
  await before(page);
  // Not until "load": a stylesheet held back on purpose holds that back too.
  await page.goto(origin, { waitUntil: "domcontentloaded" });
  return {
    page,
    problems,
    log: () => page.evaluate(() => window.__log),
    mounted: (id) => page.waitForSelector(`#${id}[data-cf-mounted]`, { timeout: 5000 }),
    is: (id) => page.evaluate((id) => document.getElementById(id)?.hasAttribute("data-cf-mounted"), id),
  };
}
/** Fail the first `times` requests for `pattern`, then let them through. */
const failing = (pattern, times) => async (page) => {
  let left = times;
  await page.route(pattern, (route) => (left-- > 0 ? route.abort() : route.continue()));
};
const broken = (page) => page.addInitScript(() => (window.__broken = true));
const colour = (page, id) =>
  page.evaluate((id) => getComputedStyle(document.querySelector(`#${id} .plain`)).color, id);

const cases = {
  // #108: a visible component whose load failed mounts when another one does.
  "#108 retry when another mounts": async () => {
    // The stylesheet, since a browser may remember that a module failed to load.
    const { page, mounted, is } = await open(
      island("seen", "Lost", "visible") + island("touch", "Plain", "interaction"),
      failing("**/lost.css", 1),
    );
    await page.waitForEvent("console", (message) => message.text().includes("did not mount"));
    await page.waitForTimeout(200);
    assert.equal(await is("seen"), false);
    assert.equal(await page.textContent("#seen"), "seen fallback");
    await page.hover("#touch");
    await mounted("touch");
    await mounted("seen");
    await page.close();
  },

  // ...and when it comes into view again, without trying in a loop meanwhile.
  "#108 retry when shown again": async () => {
    let tries = 0;
    const { page, mounted, is } = await open(
      island("seen", "Lost", "visible") + '<div style="height:3000px"></div>',
      async (page) => {
        await page.route("**/lost.css", (route) => (++tries === 1 ? route.abort() : route.continue()));
      },
    );
    await page.waitForTimeout(500);
    assert.equal(tries, 1, "a failed component in view was tried in a loop");
    assert.equal(await is("seen"), false);
    await page.evaluate(() => scrollTo(0, 2500));
    await page.waitForTimeout(200);
    await page.evaluate(() => scrollTo(0, 0));
    await mounted("seen");
    assert.equal(tries, 2);
    await page.close();
  },

  // #109: a component mounted inside the fallback of another is unmounted with it.
  "#109 nested component is unmounted": async () => {
    const { page, problems, mounted, log } = await open(
      island("outer", "Plain", "interaction", island("inner", "Plain")),
    );
    await mounted("inner");
    await page.waitForFunction(() => window.__log.mounted.length === 1);
    await page.hover("#inner");
    await mounted("outer");
    await page.waitForFunction(() => window.__log.unmounted.length === 1);
    const seen = await log();
    assert.deepEqual(seen.unmounted, ["inner"]);
    assert.equal(await page.locator("#inner").count(), 0);
    assert.equal(await page.textContent("#outer"), "outer 0");
    assert.deepEqual(problems, []);
    await page.close();
  },

  // ...and one still loading when its place goes never mounts.
  "#109 nested component still loading": async () => {
    let release;
    const held = new Promise((done) => (release = done));
    const { page, problems, mounted, log } = await open(
      island("outer", "Plain", "now", island("inner", "Common")),
      (page) =>
        page.route("**/common.css", async (route) => {
          await held;
          await route.continue();
        }),
    );
    await mounted("outer");
    release();
    await page.waitForTimeout(400);
    const seen = await log();
    assert.deepEqual(seen.mounted, ["outer"]);
    assert.deepEqual(problems, []);
    await page.close();
  },

  // #118: a component that throws on its first render leaves the very nodes the server sent.
  "#118 a throwing render keeps the fallback": async () => {
    for (const name of ["Throws", "DeepThrows", "LayoutThrows"]) {
      const { page, mounted, is } = await open(
        island("bad", name, "interaction", '<a id="link" href="#x">the table</a>') +
          island("good", "Plain", "interaction"),
        broken,
      );
      await page.evaluate(() => (document.getElementById("link").__same = true));
      const failed = page.waitForEvent("console", (message) =>
        message.text().includes("its fallback stays"),
      );
      await page.hover("#link");
      await failed;
      await page.waitForTimeout(100);
      assert.equal(await is("bad"), false, name);
      assert.equal(await page.innerHTML("#bad"), '<a id="link" href="#x">the table</a>', name);
      assert.ok(await page.evaluate(() => document.getElementById("link").__same), name);

      // Whatever was wrong passes: it mounts cleanly, once, when another component does.
      await page.evaluate(() => (window.__broken = false));
      await page.hover("#good");
      await mounted("good");
      await mounted("bad");
      assert.equal(await page.locator("#bad .ok").count(), 1, name);
      assert.equal(await page.textContent("#bad .ok"), "bad", name);
      await page.close();
    }
  },

  // A component inside the fallback of one that fails keeps running, with its state.
  "#118 a component in a kept fallback lives on": async () => {
    const { page, mounted, is, log } = await open(
      island("outer", "Throws", "interaction", '<p id="edge">edge</p>' + island("inner", "Plain")),
      broken,
    );
    await mounted("inner");
    const failed = page.waitForEvent("console", (message) =>
      message.text().includes("its fallback stays"),
    );
    await page.hover("#edge");
    await failed;
    await page.waitForTimeout(100);
    assert.equal(await is("outer"), false);
    await page.click("#inner button");
    await page.waitForFunction(() => document.querySelector("#inner").textContent === "inner 1");
    const seen = await log();
    assert.deepEqual(seen.unmounted, []);
    await page.close();
  },

  // #107: the stylesheet is there before the component is, one link per file, in one order
  // whichever component comes first.
  "#107 stylesheets": async () => {
    const { page, problems, mounted } = await open(
      island("special", "Special") +
        island("again", "Special") +
        island("common", "Common", "interaction") +
        island("plain", "Plain"),
      (page) =>
        page.addInitScript(() => {
          // The colour each component has the moment it appears.
          window.__first = {};
          new MutationObserver(() => {
            for (const el of document.querySelectorAll("cf-js-island .plain"))
              window.__first[el.parentElement.id] ??= getComputedStyle(el).color;
          }).observe(document, { childList: true, subtree: true });
        }),
    );
    await mounted("special");
    await mounted("again");
    assert.equal(await page.evaluate(() => window.__first.special), "rgb(0, 0, 255)");
    await page.hover("#common");
    await mounted("common");
    const links = () =>
      page.$$eval('link[rel="stylesheet"]', (all) => all.map((link) => link.href.split("/").pop()));
    assert.deepEqual(await links(), ["common.css", "special.css"]);
    // The shared rules, loaded later, did not undo what \`special.css\` overrides.
    assert.equal(await colour(page, "special"), "rgb(0, 0, 255)");

    // An enhanced form swaps the page: its <head> has no such link, the new body needs one.
    await page.evaluate((html) => {
      const next = document.createElement("body");
      next.innerHTML = html;
      document.body.replaceWith(next);
      for (const link of document.querySelectorAll('link[rel="stylesheet"]')) link.remove();
      document.dispatchEvent(new Event("cf:swap"));
    }, island("next", "Special"));
    await mounted("next");
    assert.deepEqual(await links(), ["special.css"]);
    assert.equal(await colour(page, "next"), "rgb(0, 0, 255)");
    assert.deepEqual(problems, []);
    await page.close();
  },

  // An export of a CommonJS package mounts like one of an ES module.
  "CommonJS packages": async () => {
    const { page, problems, mounted } = await open(
      island("one", "CommonNamed") + island("two", "CommonDefault"),
    );
    await mounted("one");
    await mounted("two");
    assert.equal(await page.textContent("#one"), "named one");
    assert.equal(await page.textContent("#two"), "default two");
    assert.deepEqual(problems, []);
    await page.close();
  },

  // A page swap unmounts what it removes, and mounts what it brings.
  "page swap": async () => {
    const { page, problems, mounted, log } = await open(island("old", "Plain"));
    await mounted("old");
    await page.waitForFunction(() => window.__log.mounted.length === 1);
    await page.evaluate((html) => {
      document.body.innerHTML = html;
      document.dispatchEvent(new Event("cf:swap"));
    }, island("new", "Plain"));
    await mounted("new");
    await page.waitForFunction(() => window.__log.unmounted.length === 1);
    assert.deepEqual((await log()).unmounted, ["old"]);
    assert.deepEqual(problems, []);
    await page.close();
  },
};

// #134: `emit` is always the function that sends events. Data under that name is dropped, and
// the console says which component has it.
cases["#134 a prop named emit"] = async () => {
  const errors = [];
  const { page, problems, mounted } = await open(
    island("plain", "Emits") +
      island("clash", "Emits").replace('{"text":"clash"}', '{"text":"clash","emit":"data"}'),
    async (page) => {
      page.on("console", (message) => message.type() === "error" && errors.push(message.text()));
      await page.addInitScript(() => {
        window.__picked = [];
        document.addEventListener("picked", (event) =>
          window.__picked.push([event.target.id, event.detail.text]),
        );
      });
    },
  );
  for (const id of ["plain", "clash"]) {
    await mounted(id);
    await page.click(`#${id} button`);
  }
  assert.deepEqual(problems, []);
  assert.deepEqual(await page.evaluate(() => window.__picked), [["plain", "plain"], ["clash", "clash"]]);
  const said = errors.filter((text) => text.includes("reserved"));
  assert.equal(said.length, 1, errors.join("\n"));
  assert.match(said[0], /Emits has a prop named "emit"/);
  await page.close();
};

const failed = [];
try {
  const frameworks = process.argv.slice(2);
  for (const framework of frameworks.length ? frameworks : ["preact", "react"]) {
    files = await bundle(framework);
    // The cases of one framework share its files and nothing else... but `body`: one at a time.
    for (const [name, run] of Object.entries(cases)) {
      try {
        await run();
        console.log(`js-loader: ok ${framework}: ${name}`);
      } catch (error) {
        failed.push(name);
        console.error(`js-loader: FAILED ${framework}: ${name}\n${error.stack}`);
      }
    }
  }
} finally {
  await browser.close();
  server.close();
}
if (failed.length) {
  process.exitCode = 1;
  console.error(`js-loader: ${failed.length} failed`);
} else console.log("js-loader: all checks passed");
