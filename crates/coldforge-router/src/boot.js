// Coldforge: start the islands on this page, each when its data-load says.
const __cf_islands = { __CF_ISLANDS__ };
// The wasm is fetched once, when the first island needs it: a page whose islands all wait
// downloads nothing until one of them is due. Loads asked for at the same time share one
// fetch; a load that failed is forgotten, so the next island that needs it tries again.
let __cf_wasm;
const __cf_ready = () =>
  (__cf_wasm ??= __wbg_init({ module_or_path: "__CF_WASM_URL__" }).catch((error) => {
    __cf_wasm = undefined;
    console.error(`coldforge: the islands did not load (${error}); the next interaction tries again`);
    throw error;
  }));
const __cf_started = new WeakSet();
// Resolves to whether the island is running.
const __cf_start = (island) =>
  __cf_ready().then(
    () => {
      if (__cf_started.has(island)) return true;
      __cf_started.add(island);
      const start = __cf_islands[island.dataset.cf];
      if (start) start(island);
      else console.error(`coldforge: no island named ${island.dataset.cf} in ${import.meta.url}`);
      return true;
    },
    () => false,
  );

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

// "interaction": the first pointer, focus or touch starts loading, and after a failed load the
// next one tries again. A click that lands before the island is ready is held back and
// replayed once it is, on the HTML element it hit: a click on an SVG icon's <path> goes to its
// button, as the browser's own activation does. When the load fails, the click is replayed
// as it was, without the island, so a link or a submit button still does its job.
let __cf_replaying = false;
const __cf_on_interaction = (island) => {
  const types = ["pointerover", "focusin", "touchstart"];
  const arm = () => {
    const go = () => {
      for (const type of types) island.removeEventListener(type, go);
      __cf_start(island).then((running) => running || arm());
    };
    for (const type of types) island.addEventListener(type, go, { passive: true });
  };
  arm();
  island.addEventListener(
    "click",
    (event) => {
      if (__cf_started.has(island) || __cf_replaying) return;
      event.preventDefault();
      event.stopPropagation();
      let target = event.target;
      while (target && !(target instanceof HTMLElement)) target = target.parentElement;
      __cf_start(island).then((running) => {
        if (!target || !target.isConnected) return;
        __cf_replaying = !running;
        try {
          target.click();
        } finally {
          __cf_replaying = false;
        }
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

// The parts of <head> that change from page to page: the title, `Metadata`'s description,
// canonical URL, Open Graph tags and stylesheets. Elements both pages have stay as they are;
// the new page's stylesheets are added and loaded before its body shows, and the old page's
// go after. Resolves to a function that removes them.
const __cf_managed = 'meta[name], meta[property], link[rel="canonical"], link[rel="stylesheet"]';
const __cf_head = async (doc) => {
  document.title = doc.title;
  const current = new Map();
  for (const el of document.head.querySelectorAll(__cf_managed)) current.set(el.outerHTML, el);
  const added = [];
  let previous = null;
  for (const el of doc.head.querySelectorAll(__cf_managed)) {
    const kept = current.get(el.outerHTML);
    if (kept) {
      current.delete(el.outerHTML);
      previous = kept;
      continue;
    }
    const node = document.adoptNode(el);
    if (previous) previous.after(node);
    else document.head.prepend(node);
    previous = node;
    added.push(node);
  }
  const loading = added
    .filter((el) => el.matches('link[rel="stylesheet"]'))
    .map(
      (link) =>
        new Promise((done) => {
          link.addEventListener("load", done);
          link.addEventListener("error", done);
        }),
    );
  await Promise.race([Promise.all(loading), new Promise((done) => setTimeout(done, 3000))]);
  return () => {
    for (const el of current.values()) el.remove();
  };
};

// `<ActionForm>`s (`data-cf-form`) post with `fetch` instead of navigating, so the page, its
// islands and what the visitor has open survive. The answer is the page the plain post would
// have shown (the redirect target, or the form again with its errors), and it replaces the
// body and the page's part of <head>. A submit an island already handled (`defaultPrevented`)
// is left alone. Anything this cannot show (a network error, not HTML, 403, 413) is submitted
// natively instead.
//
// A form that is sending has `aria-busy="true"`, and submitting it again does nothing, so a
// double click posts once. Other forms still post; the answer to the last form submitted is
// the page, and an earlier answer that arrives after it is dropped.
let __cf_latest = 0;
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
const __cf_native = (form, submitter) => {
  if (submitter && submitter.name) {
    const input = document.createElement("input");
    input.type = "hidden";
    input.name = submitter.name;
    input.value = submitter.value;
    form.append(input);
  }
  HTMLFormElement.prototype.submit.call(form);
};
document.addEventListener("submit", async (event) => {
  const form = event.target;
  if (event.defaultPrevented || !form.matches("form[data-cf-form]")) return;
  event.preventDefault();
  if (form.getAttribute("aria-busy") === "true") return;
  form.setAttribute("aria-busy", "true");
  const turn = ++__cf_latest;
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
    form.removeAttribute("aria-busy");
    if (turn === __cf_latest) __cf_native(form, submitter);
    return;
  }
  form.removeAttribute("aria-busy");
  if (turn !== __cf_latest) return;
  const tidy = await __cf_head(doc);
  if (turn !== __cf_latest) return;
  // A redirect elsewhere is a new page: its address, from the top. A `422` is the form again
  // (sent back to its page, or rendered at `/_cf/action/<hash>`): the address stays, and the
  // first field with an error gets the focus.
  const again = res.status === 422;
  if (res.redirected && !again) {
    history.replaceState({ cf: 1 }, "");
    history.pushState({ cf: 1 }, "", res.url);
  }
  // A page with `<Await>` blocks arrived whole, but its swap scripts do not run here.
  for (const block of doc.querySelectorAll('template[id^="cf-r"]')) __cf_swap_in(doc, block);
  // Nor do its module scripts, such as the npm components' loader: import them (a module the
  // page has already loaded runs only once), then tell them the body changed.
  const modules = [...doc.querySelectorAll('script[type="module"][src]')].map((s) => s.src);
  document.body.replaceWith(document.adoptNode(doc.body));
  tidy();
  if (again) document.querySelector('[aria-invalid="true"]')?.focus();
  else if (res.redirected) scrollTo(0, 0);
  __cf_scan();
  for (const src of modules) import(src).catch(() => {});
  document.dispatchEvent(new Event("cf:swap"));
});
// Back and forward across pages this script swapped in: load the page that belongs there.
addEventListener("popstate", (event) => event.state?.cf && location.reload());
