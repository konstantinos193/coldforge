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
// The running islands, each with the function that disposes it, for page swaps to stop.
const __cf_running = new Map();
// "visible" islands that were seen while the wasm failed to load: they start as soon as it
// loads, for whichever island.
const __cf_waiting = new Set();
// Resolves to whether the island is running.
const __cf_start = (island) =>
  __cf_ready().then(
    () => {
      // An island a page swap removed while the wasm loaded stays unstarted.
      if (!__cf_started.has(island) && island.isConnected) {
        __cf_started.add(island);
        const start = __cf_islands[island.dataset.cf];
        if (start) {
          const dispose = start(island);
          if (typeof dispose === "function") __cf_running.set(island, dispose);
        } else console.error(`coldforge: no island named ${island.dataset.cf} in ${import.meta.url}`);
      }
      for (const waiting of __cf_waiting) {
        __cf_waiting.delete(waiting);
        __cf_watch(waiting, false);
        if (waiting.isConnected) __cf_start(waiting);
      }
      return true;
    },
    () => false,
  );
// Dispose the running islands that are no longer in the document.
const __cf_stop = () => {
  for (const [island, dispose] of __cf_running) {
    if (island.isConnected) continue;
    __cf_running.delete(island);
    try {
      dispose();
    } catch (error) {
      console.error(error);
    }
  }
  for (const island of __cf_waiting) island.isConnected || __cf_waiting.delete(island);
};

// `<cf-island>` is `display: contents` and has no box of its own, so "visible" watches the
// elements inside it, past any that are `display: contents` too (an island at its root, a
// wrapper). An island with no element to watch starts at once. When the load fails, the island
// waits: it starts when it comes into view again, or when the wasm loads for another island.
const __cf_owner = new WeakMap();
const __cf_left = new WeakSet();
const __cf_boxes = (el) =>
  [...el.children].flatMap((child) =>
    getComputedStyle(child).display === "contents" ? __cf_boxes(child) : child,
  );
// What is watched for each island, to stop watching the same elements.
const __cf_watched = new WeakMap();
// Returns whether there is anything to watch.
const __cf_watch = (island, on) => {
  const boxes = on ? __cf_boxes(island) : __cf_watched.get(island) ?? [];
  __cf_watched.set(island, boxes);
  for (const box of boxes) {
    __cf_owner.set(box, island);
    on ? __cf_seen.observe(box) : __cf_seen.unobserve(box);
  }
  return boxes.length > 0;
};
const __cf_seen =
  "IntersectionObserver" in window &&
  new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const island = __cf_owner.get(entry.target);
        if (!island || __cf_started.has(island)) continue;
        if (!entry.isIntersecting) {
          // Out of view after a failed load: the next time it shows, it tries again.
          if (__cf_waiting.has(island)) __cf_left.add(island);
          continue;
        }
        if (__cf_waiting.has(island) && !__cf_left.has(island)) continue;
        __cf_waiting.delete(island);
        __cf_left.delete(island);
        __cf_watch(island, false);
        __cf_start(island).then((running) => {
          if (running || !island.isConnected) return;
          __cf_waiting.add(island);
          __cf_watch(island, true);
        });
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
      // A modified click on a link (a new tab, a new window, a download) is the browser's to
      // do: replaying it later would drop the modifier and its user activation.
      if (
        (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) &&
        event.target instanceof Element &&
        event.target.closest("a[href], area[href]")
      ) {
        __cf_start(island);
        return;
      }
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

// Islands already looked at: one that waits must not be made to wait twice.
const __cf_scanned = new WeakSet();
const __cf_scan = () => {
  for (const island of document.querySelectorAll("cf-island")) {
    // An island inside another is hydrated by its parent.
    if (island.parentElement && island.parentElement.closest("cf-island")) continue;
    const when = island.dataset.load;
    if (__cf_scanned.has(island)) continue;
    __cf_scanned.add(island);
    if (when === "visible" && __cf_seen && __cf_watch(island, true)) {
      // Starts when it is seen.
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
// `<Live>` blocks were replaced: stop the islands that went, and start the new ones.
document.addEventListener("cf:live", () => {
  __cf_stop();
  __cf_scan();
});

// The parts of <head> that change from page to page: the title, `Metadata`'s description,
// canonical URL, Open Graph tags and stylesheets. Elements both pages have stay, in the new
// page's order;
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
      // Order matters in the cascade: a stylesheet both pages have moves to where the new page
      // has it. One already in place stays, and is not loaded again.
      if (previous && previous.compareDocumentPosition(kept) & Node.DOCUMENT_POSITION_PRECEDING)
        previous.after(kept);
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
// A form's own properties, read past its fields: an `<input name="action">` is `form.action`.
const __cf_get = (form, name) =>
  Object.getOwnPropertyDescriptor(HTMLFormElement.prototype, name).get.call(form);
const __cf_attr = (el, name) => Element.prototype.getAttribute.call(el, name);
const __cf_set = (el, name, value) =>
  value == null
    ? Element.prototype.removeAttribute.call(el, name)
    : Element.prototype.setAttribute.call(el, name, value);
// Where and how the submission goes: the submitter's `formaction`, `formenctype` and
// `formtarget` win over the form's own.
const __cf_target = (form, submitter) => {
  // `false` when there is no submitter (`requestSubmit()`, implicit submission) or it does not
  // override the form.
  const by = (attr) => (submitter && submitter.hasAttribute(attr) ? __cf_attr(submitter, attr) : false);
  return {
    action: by("formaction") === false ? __cf_get(form, "action") : submitter.formAction,
    enctype: by("formenctype") === false ? __cf_get(form, "enctype") : submitter.formEnctype,
    target:
      by("formtarget") === false
        ? __cf_attr(form, "target") ??
          document.querySelector("base[target]")?.getAttribute("target") ??
          ""
        : submitter.formTarget,
  };
};
// Whether a target names this page's own browsing context.
const __cf_here = (target) => {
  const name = target.toLowerCase();
  return (
    name === "" ||
    name === "_self" ||
    (name === "_top" && window.top === window) ||
    (name === "_parent" && window.parent === window)
  );
};
const __cf_native = (form, submitter) => {
  if (submitter && submitter.name) {
    const input = document.createElement("input");
    input.type = "hidden";
    input.name = submitter.name;
    input.value = submitter.value;
    Element.prototype.append.call(form, input);
  }
  HTMLFormElement.prototype.submit.call(form);
};
document.addEventListener("submit", async (event) => {
  const form = event.target;
  if (event.defaultPrevented || !Element.prototype.matches.call(form, "form[data-cf-form]")) return;
  const submitter = event.submitter;
  const { action, enctype, target } = __cf_target(form, submitter);
  // A form that opens in another tab or frame leaves this page as it is: the browser's job.
  if (!__cf_here(target)) return;
  event.preventDefault();
  if (__cf_attr(form, "aria-busy") === "true") return;
  __cf_set(form, "aria-busy", "true");
  const turn = ++__cf_latest;
  const data = new FormData(form, submitter);
  let res, doc;
  try {
    res = await fetch(action, {
      method: "POST",
      body: enctype === "multipart/form-data" ? data : new URLSearchParams(data),
      credentials: "same-origin",
      redirect: "follow",
    });
    if (!/html/.test(res.headers.get("content-type")) || res.status == 403 || res.status == 413)
      throw 0;
    doc = new DOMParser().parseFromString(await res.text(), "text/html");
  } catch {
    __cf_set(form, "aria-busy", null);
    if (turn === __cf_latest) __cf_native(form, submitter);
    return;
  }
  __cf_set(form, "aria-busy", null);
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
  // A page with `<Await>` blocks arrived whole, but its swap scripts do not run here. Their ids
  // are `cf-r` and a number: the app's own `cf-report` template is not one.
  for (const block of doc.querySelectorAll('template[id^="cf-r"]'))
    if (/^cf-r\d+$/.test(block.id)) __cf_swap_in(doc, block);
  // Nor do its module scripts, such as the npm components' loader: import them (a module the
  // page has already loaded runs only once), then tell them the body changed.
  const modules = [...doc.querySelectorAll('script[type="module"][src]')].map((s) => s.src);
  // The new page's language and direction, as a navigation would have them.
  for (const name of ["lang", "dir"])
    __cf_set(document.documentElement, name, doc.documentElement.getAttribute(name));
  document.body.replaceWith(document.adoptNode(doc.body));
  tidy();
  __cf_stop();
  if (again) document.querySelector('[aria-invalid="true"]')?.focus();
  else if (res.redirected) scrollTo(0, 0);
  __cf_scan();
  for (const src of modules) import(src).catch(() => {});
  document.dispatchEvent(new Event("cf:swap"));
});
// Back and forward across pages this script swapped in: load the page that belongs there.
addEventListener("popstate", (event) => event.state?.cf && location.reload());
