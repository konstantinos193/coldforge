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
