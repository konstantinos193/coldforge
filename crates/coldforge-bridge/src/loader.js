// Coldforge: mount the npm components on this page (`<cf-js-island>`), each when its data-load
// says. Each component is a chunk of its own, and the framework is fetched with the first one,
// so a page whose components all wait downloads nothing more until one of them is due.
// What a CommonJS package exports is all under `default`, as `import()` gives it.
const __cf_export = (module, name) => {
  if (name !== "default") return module[name] ?? module.default?.[name];
  return module.default?.__esModule ? module.default.default : module.default;
};
const __cf_js = { __CF_JS_ISLANDS__ };
const __cf_framework = __CF_FRAMEWORK__;
// The stylesheets of each component that imports CSS, by file name, and the order they go in.
const { of: __cf_css_of, order: __cf_css_order } = __CF_JS_CSS__;

// The framework, loaded once. A load that failed is forgotten, so the next component tries again.
let __cf_runtime;
const __cf_ready = () =>
  (__cf_runtime ??= __cf_framework().catch((error) => {
    __cf_runtime = undefined;
    throw error;
  }));

// The server's props: an object's fields are the component's props, `null` is none, and
// anything else is the `value` prop. `emit` dispatches a bubbling event from the island; the
// name is reserved, so data under it is dropped, with an error saying so.
const __cf_props = (island) => {
  const data = JSON.parse(island.dataset.props ?? "null");
  const props =
    data === null ? {} : typeof data === "object" && !Array.isArray(data) ? data : { value: data };
  if ("emit" in props)
    console.error(
      `coldforge: ${island.dataset.cfJs} has a prop named "emit", which is reserved for the function that sends events; rename the prop`,
    );
  props.emit = (name, detail) =>
    island.dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
  return props;
};

// A component's stylesheets, each loaded once per page and before the component shows.
// Components that import the same CSS share one. The links keep one order, whichever component
// comes first. An enhanced form takes the old page's stylesheets out, so a link that left is
// added again.
const __cf_links = new Map();
const __cf_styles = (name) =>
  Object.prototype.hasOwnProperty.call(__cf_css_of, name)
    ? Promise.all(__cf_css_of[name].map(__cf_style))
    : undefined;
const __cf_style = (file) => {
  const known = __cf_links.get(file);
  if (known?.link.isConnected) return known.loaded;
  const link = document.createElement("link");
  link.rel = "stylesheet";
  link.href = new URL(file, import.meta.url).href;
  const loaded = new Promise((done, fail) => {
    link.onload = done;
    link.onerror = () => {
      link.remove();
      fail(new Error(`${link.href} did not load`));
    };
  });
  __cf_links.set(file, { link, loaded });
  const after = __cf_css_order
    .slice(__cf_css_order.indexOf(file) + 1)
    .map((later) => __cf_links.get(later)?.link)
    .find((later) => later?.isConnected);
  if (after) after.before(link);
  else document.head.append(link);
  return loaded;
};

const __cf_started = new WeakSet();
const __cf_mounted = new Set();
// Components whose load or first render failed: they get another try when one mounts.
const __cf_failed = new Set();
// Resolves to whether the component is mounted; on failure the server's fallback stays.
const __cf_start = async (island) => {
  if (__cf_started.has(island)) return true;
  __cf_started.add(island);
  __cf_failed.delete(island);
  const name = island.dataset.cfJs;
  const load = Object.prototype.hasOwnProperty.call(__cf_js, name) ? __cf_js[name] : undefined;
  if (!load) {
    console.error(`coldforge: no npm component ${name} in ${import.meta.url}`);
    return true;
  }
  let fallback;
  try {
    const [runtime, component] = await Promise.all([__cf_ready(), load(), __cf_styles(name)]);
    if (component == null) throw new Error("the module has no such export");
    if (!island.isConnected) {
      // It left while loading. If it was in the fallback of a component that then fails to
      // mount, it comes back and starts again.
      __cf_started.delete(island);
      return true;
    }
    fallback = [...island.childNodes];
    __cf_mounted.add(island);
    await runtime.mount(component, __cf_props(island), island);
    // Unmounted while it was mounting: the page was swapped.
    if (!__cf_mounted.has(island)) return true;
    island.setAttribute("data-cf-mounted", "");
  } catch (error) {
    __cf_mounted.delete(island);
    __cf_started.delete(island);
    if (fallback) {
      // Rendering took the fallback out: put it back, and start the components in it that
      // found themselves gone.
      island.replaceChildren(...fallback);
      __cf_scan(island);
    }
    if (island.isConnected) __cf_failed.add(island);
    console.error(`coldforge: ${name} did not mount (${error}); its fallback stays`);
    return false;
  }
  if (__cf_seen) __cf_seen.unobserve(island);
  // Components inside the fallback this one replaced.
  __cf_sweep();
  // Whatever stopped the others may have passed.
  for (const other of [...__cf_failed]) __cf_start(other);
  return true;
};

// Unmount the components that are no longer in the page.
const __cf_sweep = () => {
  for (const island of __cf_failed) if (!island.isConnected) __cf_failed.delete(island);
  for (const island of __cf_mounted) {
    if (island.isConnected) continue;
    __cf_mounted.delete(island);
    __cf_started.delete(island);
    __cf_ready().then((runtime) => runtime.unmount(island), () => {});
  }
};

// An island is watched until it mounts, so one whose load failed tries again when it comes back
// into view.
const __cf_seen =
  "IntersectionObserver" in window &&
  new IntersectionObserver(
    (entries) => {
      for (const entry of entries) if (entry.isIntersecting) __cf_start(entry.target);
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
  __cf_armed.add(island);
  const go = () => {
    for (const type of types) island.removeEventListener(type, go);
    __cf_armed.delete(island);
    __cf_start(island).then((mounted) => mounted || __cf_on_interaction(island));
  };
  for (const type of types) island.addEventListener(type, go, { passive: true });
};

// Islands that wait for the browser to be idle or for the visitor: not made to wait twice.
const __cf_armed = new WeakSet();
const __cf_scan = (root) => {
  for (const island of root.querySelectorAll("cf-js-island")) {
    if (__cf_started.has(island)) continue;
    const when = island.dataset.load;
    if (when === "idle" || when === "interaction") {
      if (__cf_armed.has(island)) continue;
      __cf_armed.add(island);
    }
    if (when === "visible" && __cf_seen) __cf_seen.observe(island);
    else if (when === "idle") __cf_idle(() => (__cf_armed.delete(island), __cf_start(island)));
    else if (when === "interaction") __cf_on_interaction(island);
    else __cf_start(island);
  }
};
__cf_scan(document);

// The islands script swapped in a new page (an `<ActionForm>` posted with `fetch`): unmount
// the components that left with the old body, and start the new ones.
// The same when `<Live>` blocks were replaced.
for (const swapped of ["cf:swap", "cf:live"])
  document.addEventListener(swapped, () => {
    __cf_sweep();
    __cf_scan(document);
  });
