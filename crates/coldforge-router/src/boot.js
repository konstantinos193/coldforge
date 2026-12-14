// Coldforge: start the islands on this page, each when its data-load says.
const __cf_islands = { __CF_ISLANDS__ };
// The wasm is fetched once, when the first island needs it: a page whose islands all wait
// downloads nothing until one of them is due.
let __cf_wasm;
const __cf_ready = () => (__cf_wasm ??= __wbg_init({ module_or_path: "__CF_WASM_URL__" }));
const __cf_started = new WeakSet();
const __cf_start = (island) =>
  __cf_ready().then(() => {
    if (__cf_started.has(island)) return;
    __cf_started.add(island);
    const start = __cf_islands[island.dataset.cf];
    if (start) start(island);
    else console.error(`coldforge: no island named ${island.dataset.cf} in ${import.meta.url}`);
  });

// `<cf-island>` is `display: contents` and has no box of its own, so "visible" watches the
// elements inside it.
const __cf_owner = new WeakMap();
const __cf_seen =
  "IntersectionObserver" in window &&
  new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const island = __cf_owner.get(entry.target);
        if (!entry.isIntersecting || !island) continue;
        for (const child of island.children) __cf_seen.unobserve(child);
        __cf_start(island);
      }
    },
    { rootMargin: "200px" },
  );
const __cf_idle = window.requestIdleCallback
  ? (f) => requestIdleCallback(f, { timeout: 2000 })
  : (f) => setTimeout(f, 200);

// "interaction": the first pointer, focus or touch starts loading. A click that lands before
// the island is ready is held back and replayed on the same element once it is.
const __cf_on_interaction = (island) => {
  const go = () => __cf_start(island);
  for (const type of ["pointerover", "focusin", "touchstart"]) {
    island.addEventListener(type, go, { once: true, passive: true });
  }
  island.addEventListener(
    "click",
    (event) => {
      if (__cf_started.has(island)) return;
      event.preventDefault();
      event.stopPropagation();
      const target = event.target;
      __cf_start(island).then(() => {
        if (target.isConnected && typeof target.click === "function") target.click();
      });
    },
    { capture: true },
  );
};

const __cf_scan = () => {
  for (const island of document.querySelectorAll("cf-island")) {
    // An island inside another is hydrated by its parent.
    if (island.parentElement && island.parentElement.closest("cf-island")) continue;
    const when = island.dataset.load;
    if (when === "visible" && __cf_seen && island.children.length > 0) {
      for (const child of island.children) {
        __cf_owner.set(child, island);
        __cf_seen.observe(child);
      }
    } else if (when === "idle") {
      __cf_idle(() => __cf_start(island));
    } else if (when === "interaction") {
      __cf_on_interaction(island);
    } else {
      __cf_start(island);
    }
  }
};
__cf_scan();

// `<ActionForm>`s (`data-cf-form`) post with `fetch` instead of navigating, so the page, its
// islands and what the visitor has open survive. The answer is the page the plain post would
// have shown (the redirect target, or the form again with its errors), and it replaces the
// body. A submit an island already handled (`defaultPrevented`) is left alone. Anything this
// cannot show (a network error, not HTML, 403, 413) is submitted natively instead.
// Put an `<Await>` block where its placeholder and fallback are (the server's swap script,
// for pages fetched here).
const __cf_swap_in = (doc, block) => {
  const id = block.id.slice(4);
  const start = doc.getElementById("cf-a" + id);
  if (start) {
    const end = "/cf-a" + id;
    let node = start.nextSibling;
    while (node && !(node.nodeType === 8 && node.data === end)) {
      const next = node.nextSibling;
      node.remove();
      node = next;
    }
    node?.remove();
    start.replaceWith(block.content);
  }
  block.remove();
};
let __cf_busy = false;
const __cf_native = (form, submitter) => {
  if (submitter && submitter.name) {
    const input = document.createElement("input");
    input.type = "hidden";
    input.name = submitter.name;
    input.value = submitter.value;
    form.append(input);
  }
  HTMLFormElement.prototype.submit.call(form);
  __cf_busy = false;
};
document.addEventListener("submit", async (event) => {
  const form = event.target;
  if (event.defaultPrevented || !form.matches("form[data-cf-form]")) return;
  event.preventDefault();
  if (__cf_busy) return;
  __cf_busy = true;
  const submitter = event.submitter;
  const data = new FormData(form, submitter);
  let res, doc;
  try {
    res = await fetch(form.action, {
      method: "POST",
      body: form.enctype === "multipart/form-data" ? data : new URLSearchParams(data),
      credentials: "same-origin",
      redirect: "follow",
    });
    if (!/html/.test(res.headers.get("content-type")) || res.status == 403 || res.status == 413)
      throw 0;
    doc = new DOMParser().parseFromString(await res.text(), "text/html");
  } catch {
    return __cf_native(form, submitter);
  }
  // A redirect is a new page: its address, from the top. Otherwise this is the form again at
  // `/_cf/action/<hash>`, and the address stays.
  if (res.redirected) {
    history.replaceState({ cf: 1 }, "");
    history.pushState({ cf: 1 }, "", res.url);
  }
  document.title = doc.title;
  // A page with `<Await>` blocks arrived whole, but its swap scripts do not run here.
  for (const block of doc.querySelectorAll('template[id^="cf-r"]')) __cf_swap_in(doc, block);
  document.body.replaceWith(document.adoptNode(doc.body));
  __cf_busy = false;
  if (res.redirected) scrollTo(0, 0);
  else document.querySelector('[aria-invalid="true"]')?.focus();
  __cf_scan();
});
// Back and forward across pages this script swapped in: load the page that belongs there.
addEventListener("popstate", (event) => event.state?.cf && location.reload());
