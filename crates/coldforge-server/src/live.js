// Coldforge: keep the <Live> blocks of this page up to date.
//
// One stream says when a tag of theirs changed. The page is then asked for again, as this
// visitor, and its new blocks replace the old ones.
const HEADERS = { accept: "text/html", "x-coldforge-live": "1" };
const HOLD = 'input:not([type="hidden"]), textarea, select, [contenteditable]';

const blocks = (root) => [...root.querySelectorAll("cf-live[data-cf-live]")];
const tagsOf = (all) => [...new Set(all.flatMap((el) => el.dataset.cfLive.split(",")))].sort().join();

let source;
let following = "";
// What the page is known to show: nothing that changed after this time.
let at = 0;
let stale = false;
let loading = false;
let ended = false;
let timer;
let retry;
let failures = 0;
// Counts the pages swapped in by a form, so an answer for the page before is dropped.
let turn = 0;
// The HTML the server last sent for a block, to leave one alone that did not change.
const sent = new WeakMap();
const htmlOf = (el) => el.innerHTML.replace(/ data-at="\d+"/g, "");
// New versions of blocks the visitor is busy in, put in place when they are done.
const held = new Map();
let holding;

const backoff = () => Math.min(30000, 1000 * 2 ** Math.min(failures++, 5)) * (0.5 + Math.random() / 2);

const close = () => {
  source?.close();
  source = undefined;
  following = "";
  clearTimeout(retry);
  retry = undefined;
};

const open = () => {
  const tags = tagsOf(blocks(document));
  if (source && tags === following) return;
  close();
  if (!tags || ended || document.visibilityState === "hidden") return;
  following = tags;
  const mine = (source = new EventSource(`/_cf/live?t=${tags}&at=${at}`));
  const heard = (event) => {
    const [time, spread] = event.data.split(" ").map(Number);
    if (event.type === "changed") {
      stale = true;
      schedule(20 + Math.random() * spread);
    }
    // An update still to come is remembered in `stale`.
    at = time;
    failures = 0;
  };
  for (const type of ["ready", "changed", "ping"]) mine.addEventListener(type, heard);
  // The browser would connect again with the time in the first address.
  mine.addEventListener("error", () => {
    if (source !== mine) return;
    close();
    retry = setTimeout(open, backoff());
  });
};

const schedule = (delay) => {
  if (timer || loading || ended) return;
  timer = setTimeout(() => {
    timer = undefined;
    refresh();
  }, delay);
};

// A field in the block has the focus, or holds something not sent yet.
const busy = (block) =>
  [...block.querySelectorAll(HOLD)].some(
    (el) =>
      el === document.activeElement ||
      (el instanceof HTMLSelectElement
        ? [...el.options].some((o) => o.selected !== o.defaultSelected) &&
          // With no option marked, the browser selects the first by itself.
          ([...el.options].some((o) => o.defaultSelected) || el.selectedIndex > 0)
        : el.type === "checkbox" || el.type === "radio"
          ? el.checked !== el.defaultChecked
          : el.type === "file"
            ? el.files.length > 0
            : "defaultValue" in el && el.value !== el.defaultValue),
  );

const stop = () => {
  ended = true;
  stale = false;
  close();
};

const refresh = async () => {
  if (loading || !stale || ended) return;
  // It catches up when it is shown.
  if (document.visibilityState === "hidden") return;
  loading = true;
  stale = false;
  const mine = turn;
  let wait = 250;
  try {
    const res = await fetch(location.href, {
      headers: HEADERS,
      credentials: "same-origin",
      cache: "no-store",
    });
    const text = res.ok || res.status === 422 ? await res.text() : "";
    if (mine === turn) {
      if (res.redirected || (res.status >= 400 && res.status < 500 && res.status !== 429 && res.status !== 408)) {
        // Signed out, or no longer there: this page gets nothing more.
        stop();
      } else if (!text) throw res.status;
      else {
        failures = 0;
        show(new DOMParser().parseFromString(text, "text/html"));
      }
    }
  } catch {
    // The server is away, busy, or holds a message for the next page the visitor opens.
    if (mine === turn) stale = true;
    wait = backoff();
  }
  loading = false;
  if (stale) schedule(wait);
};

// `<Await>` blocks arrive after the page, in templates that its own script puts in place; here
// that script does not run.
const settle = (doc) => {
  for (const block of doc.querySelectorAll('template[id^="cf-r"]')) {
    if (!/^cf-r\d+$/.test(block.id)) continue;
    const id = block.id.slice(4);
    const start = doc.getElementById("cf-a" + id);
    if (start) {
      let node = start.nextSibling;
      while (node && !(node.nodeType === 8 && node.data === "/cf-a" + id)) {
        const next = node.nextSibling;
        node.remove();
        node = next;
      }
      node?.remove();
      start.replaceWith(block.content);
    }
    block.remove();
  }
};

const show = (doc) => {
  settle(doc);
  const now = blocks(document);
  const next = blocks(doc);
  if (!next.length) return stop();
  // The same block is the one with the same tags, counted from the top. Names change when the
  // app's secret does: then a page with as many blocks has the same ones.
  const byName = new Map();
  for (const el of next) {
    const name = el.dataset.cfLive;
    byName.set(name, [...(byName.get(name) ?? []), el]);
  }
  const known = now.some((el) => byName.has(el.dataset.cfLive));
  const pairs = now.map((el, i) => [
    el,
    known ? byName.get(el.dataset.cfLive)?.shift() : now.length === next.length ? next[i] : undefined,
  ]);
  const modules = [...doc.querySelectorAll('script[type="module"][src]')].map((s) => s.src);
  let changed = false;
  for (const [old, block] of pairs) {
    // One inside another came with it.
    if (!block || !old.isConnected) continue;
    held.delete(old);
    if (sent.get(old) === htmlOf(block)) old.dataset.cfLive = block.dataset.cfLive;
    else if (busy(old)) held.set(old, block);
    else changed = put(old, block) || changed;
  }
  // A block may show the page's first island: its script is not here yet. One that is runs only
  // once, and looks for new islands when told.
  for (const src of modules) import(src).catch(() => {});
  if (changed) document.dispatchEvent(new Event("cf:live"));
  hold();
  open();
};

const put = (old, block) => {
  const active = document.activeElement;
  const focused = old.contains(active) && active.id;
  const fresh = document.importNode(block, true);
  for (const el of [fresh, ...blocks(fresh)]) sent.set(el, htmlOf(el));
  old.replaceWith(fresh);
  if (focused) fresh.querySelector("#" + CSS.escape(focused))?.focus({ preventScroll: true });
  return true;
};

const hold = () => {
  if (holding || !held.size) return;
  holding = setTimeout(() => {
    holding = undefined;
    let changed = false;
    for (const [old, block] of held) {
      if (old.isConnected && busy(old)) continue;
      held.delete(old);
      if (old.isConnected) changed = put(old, block);
    }
    if (changed) {
      document.dispatchEvent(new Event("cf:live"));
      open();
    }
    hold();
  }, 300);
};

const begin = () => {
  const all = blocks(document);
  at = all.length ? Math.min(...all.map((el) => Number(el.dataset.at) || 0)) : 0;
  for (const el of all) sent.has(el) || sent.set(el, htmlOf(el));
  open();
};

document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") return close();
  open();
  if (stale) schedule(0);
});
// An open stream would keep the page out of the back/forward cache.
addEventListener("pagehide", close);
addEventListener("pageshow", (event) => {
  if (!event.persisted) return;
  open();
  if (stale) schedule(0);
});
// A form's answer replaced the page.
document.addEventListener("cf:swap", () => {
  turn++;
  ended = false;
  stale = false;
  held.clear();
  begin();
});
begin();
