// Coldforge: mount the npm components on this page (`<cf-js-island>`), each when its data-load
// says. Each component is a chunk of its own, and the framework is fetched with the first one,
// so a page whose components all wait downloads nothing more until one of them is due.
const __cf_js = { __CF_JS_ISLANDS__ };
const __cf_framework = __CF_FRAMEWORK__;

// The framework, loaded once. A load that failed is forgotten, so the next component tries again.
let __cf_runtime;
const __cf_ready = () =>
  (__cf_runtime ??= __cf_framework().catch((error) => {
    __cf_runtime = undefined;
    throw error;
  }));

// The server's props: an object's fields are the component's props, `null` is none, and
// anything else is the `value` prop. `emit` dispatches a bubbling event from the island.
const __cf_props = (island) => {
  const data = JSON.parse(island.dataset.props ?? "null");
  const props =
    data === null ? {} : typeof data === "object" && !Array.isArray(data) ? data : { value: data };
  if (!("emit" in props)) {
    props.emit = (name, detail) =>
      island.dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
  }
  return props;
};

const __cf_started = new WeakSet();
const __cf_mounted = new Set();
// Resolves to whether the component is mounted; on failure the server's fallback stays.
const __cf_start = async (island) => {
  if (__cf_started.has(island)) return true;
  __cf_started.add(island);
  const name = island.dataset.cfJs;
  const load = Object.prototype.hasOwnProperty.call(__cf_js, name) ? __cf_js[name] : undefined;
  if (!load) {
    console.error(`coldforge: no npm component ${name} in ${import.meta.url}`);
    return true;
  }
  try {
    const [runtime, component] = await Promise.all([__cf_ready(), load()]);
    if (component == null) throw new Error("the module has no such export");
    if (!island.isConnected) return true;
    runtime.mount(component, __cf_props(island), island);
    island.setAttribute("data-cf-mounted", "");
    __cf_mounted.add(island);
    return true;
  } catch (error) {
    __cf_started.delete(island);
    console.error(`coldforge: ${name} did not mount (${error}); its fallback stays`);
    return false;
  }
};

const __cf_seen =
  "IntersectionObserver" in window &&
  new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        __cf_seen.unobserve(entry.target);
        __cf_start(entry.target);
      }
    },
    { rootMargin: "200px" },
  );
const __cf_idle = window.requestIdleCallback
  ? (f) => requestIdleCallback(f, { timeout: 2000 })
  : (f) => setTimeout(f, 200);
// "interaction": the first pointer, focus or touch starts loading; after a failed load the
// next one tries again.
const __cf_on_interaction = (island) => {
  const types = ["pointerover", "focusin", "touchstart"];
  const go = () => {
    for (const type of types) island.removeEventListener(type, go);
    __cf_start(island).then((mounted) => mounted || __cf_on_interaction(island));
  };
  for (const type of types) island.addEventListener(type, go, { passive: true });
};

const __cf_scan = () => {
  for (const island of document.querySelectorAll("cf-js-island")) {
    if (__cf_started.has(island)) continue;
    const when = island.dataset.load;
    if (when === "visible" && __cf_seen) __cf_seen.observe(island);
    else if (when === "idle") __cf_idle(() => __cf_start(island));
    else if (when === "interaction") __cf_on_interaction(island);
    else __cf_start(island);
  }
};
__cf_scan();

// The islands script swapped in a new page (an `<ActionForm>` posted with `fetch`): unmount
// the components that left with the old body, and start the new ones.
document.addEventListener("cf:swap", () => {
  for (const island of __cf_mounted) {
    if (island.isConnected) continue;
    __cf_mounted.delete(island);
    __cf_ready().then((runtime) => runtime.unmount(island), () => {});
  }
  __cf_scan();
});
