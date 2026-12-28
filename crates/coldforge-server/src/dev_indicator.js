// The `coldforge dev` indicator: a badge in a corner of every page that shows the build state,
// reloads after a rebuild, and opens the compiler's errors when a build fails. Drag it to any
// corner; it remembers where.
//
// It listens to the server-sent events of `coldforge dev` (see coldforge-cli/src/dev.rs):
// `building`, `reload`, `ready` and `failed`. Everything lives in a shadow root, so the app's CSS
// cannot change it and its CSS cannot leak into the app. Only dev pages carry this script.
(() => {
  if (window.__coldforgeDev) return;
  window.__coldforgeDev = true;

  const PORT = __COLDFORGE_DEV_PORT__;
  const CORNERS = { tl: "Top left", tr: "Top right", bl: "Bottom left", br: "Bottom right" };
  const KEY = "coldforge-dev:";
  // The page's Content-Security-Policy allows styles by nonce: hand ours to the badge's <style>.
  const NONCE = document.currentScript && document.currentScript.nonce;
  const STYLE = NONCE ? `<style nonce="${NONCE}">` : "<style>";

  const load = (store, key) => {
    try {
      return window[store].getItem(KEY + key);
    } catch {
      return null;
    }
  };
  const save = (store, key, value) => {
    try {
      if (value == null) window[store].removeItem(KEY + key);
      else window[store].setItem(KEY + key, value);
    } catch {}
  };
  const loadList = (store, key) => {
    try {
      const value = JSON.parse(load(store, key));
      return Array.isArray(value) ? value : [];
    } catch {
      return [];
    }
  };

  let corner = load("localStorage", "corner") in CORNERS ? load("localStorage", "corner") : "br";
  let hidden = load("sessionStorage", "hidden") === "1";
  let history = loadList("sessionStorage", "history"); // [{ at, millis, ok }]
  let state = "connecting";
  let wasOffline = false;
  let build = null; // { millis, at, changed } of the build the app runs
  let changing = null; // what the running build is for
  let buildingSince = 0;
  let failure = null; // { message, blocks }
  let flashUntil = 0;
  let flashTimer = 0;

  const LOGO = `<svg class="logo" viewBox="0 0 32 32" aria-hidden="true"><path class="hex" d="M16 1.5 28.5 8.75v14.5L16 30.5 3.5 23.25V8.75z"/><path class="flame" d="M16 7.5c1.3 3.4 5.2 5.9 5.2 11.1 0 3.4-2.3 6-5.2 6s-5.2-2.6-5.2-6c0-2.5 1.2-4.2 2.4-5.6.2 1.8 1 3 2.1 3.6-.3-3.3.1-6.1.7-9.1z"/></svg>`;

  const host = document.createElement("coldforge-dev");
  const root = host.attachShadow({ mode: "open" });
  root.innerHTML = `${STYLE}
:host{all:initial;
--bg:#000;--bg-1:#0a0a0a;--bg-2:#141414;--border:#1f1f1f;--border-2:#2e2e2e;
--text:#ededed;--body:#c2c2c2;--muted:#a1a1a1;--dim:#6b6b6b;
--accent:#ff7a3d;--ice:#7cc4fa;--error:#f85149;
--sans:"Inter",system-ui,-apple-system,"Segoe UI",Roboto,Arial,sans-serif;
--mono:"JetBrains Mono",ui-monospace,"Cascadia Mono",Menlo,Consolas,monospace;
--gap:16px;--ease:cubic-bezier(.2,.9,.25,1)}
@media print{:host{display:none!important}}
*{box-sizing:border-box}
[hidden]{display:none!important}
button{all:unset;box-sizing:border-box;cursor:pointer;font:inherit;color:inherit}
button:focus-visible{outline:2px solid var(--ice);outline-offset:2px}
.logo{display:block;width:18px;height:18px}
.logo .hex{fill:var(--accent);transition:fill .3s}
.logo .flame{fill:#000;transform-origin:16px 24px}

.cf{--tone:var(--dim);position:fixed;z-index:2147483646;display:flex;flex-direction:column;align-items:flex-end;gap:10px;
color:var(--text);font:400 13px/1.45 var(--sans);-webkit-font-smoothing:antialiased;
right:calc(var(--gap) + env(safe-area-inset-right,0px));bottom:calc(var(--gap) + env(safe-area-inset-bottom,0px))}
.cf[data-corner=bl],.cf[data-corner=tl]{right:auto;left:calc(var(--gap) + env(safe-area-inset-left,0px));align-items:flex-start}
.cf[data-corner=tl],.cf[data-corner=tr]{bottom:auto;top:calc(var(--gap) + env(safe-area-inset-top,0px));flex-direction:column-reverse}
.cf[data-state=ready]{--tone:var(--ice)}
.cf[data-state=building]{--tone:var(--accent)}
.cf[data-state=failed]{--tone:var(--error)}

.badge{position:relative;display:inline-flex;align-items:center;gap:10px;height:40px;padding:0 16px 0 5px;border-radius:999px;
background:rgba(10,10,10,.88);-webkit-backdrop-filter:saturate(180%) blur(12px);backdrop-filter:saturate(180%) blur(12px);
border:1px solid var(--border-2);box-shadow:0 0 0 1px rgba(0,0,0,.7),0 12px 32px rgba(0,0,0,.55);
font-weight:500;cursor:grab;touch-action:none;user-select:none;-webkit-user-select:none;
transition:padding .3s var(--ease),gap .3s var(--ease),border-color .25s,box-shadow .25s,transform .2s var(--ease)}
.badge:hover{border-color:#3d3d3d}
.badge::after{content:"";position:absolute;left:18px;right:18px;bottom:-1px;height:1px;opacity:0;
background:linear-gradient(90deg,transparent,var(--accent),transparent);background-size:50% 100%;background-repeat:no-repeat;transition:opacity .2s}
.mark{position:relative;display:grid;place-items:center;flex:none;width:30px;height:30px;border-radius:999px;
background:var(--bg-2);border:1px solid var(--border-2);transition:border-color .3s,box-shadow .3s}
.count{position:absolute;top:-5px;right:-7px;min-width:17px;height:17px;padding:0 5px;border-radius:999px;background:var(--error);
color:#fff;font:600 10.5px/17px var(--sans);text-align:center;box-shadow:0 0 0 2px var(--bg-1)}
.label{display:inline-flex;align-items:center;gap:9px;max-width:240px;white-space:nowrap;overflow:hidden;
transition:max-width .3s var(--ease),opacity .2s}
.dot{flex:none;width:7px;height:7px;border-radius:50%;background:var(--tone);box-shadow:0 0 0 3px color-mix(in srgb,var(--tone) 20%,transparent)}
.time{color:var(--muted);font:400 12px var(--mono)}

.quiet .badge{padding:0 4px;gap:0}
.quiet .label{max-width:0;opacity:0}
.quiet:not(.dragging) .badge:hover,.quiet .badge:focus-visible{padding:0 16px 0 5px;gap:10px}
.quiet:not(.dragging) .badge:hover .label,.quiet .badge:focus-visible .label{max-width:240px;opacity:1}
.flash .badge{border-color:rgba(124,196,250,.55);box-shadow:0 0 0 1px rgba(0,0,0,.7),0 0 0 5px rgba(124,196,250,.1),0 12px 32px rgba(0,0,0,.55)}
.cf[data-state=building] .badge::after{opacity:1;animation:cf-sweep 1.3s linear infinite}
.cf[data-state=building] .mark{border-color:rgba(255,122,61,.6);animation:cf-heat 1.4s ease-in-out infinite}
.cf[data-state=building] .flame{animation:cf-flicker .5s ease-in-out infinite alternate}
.cf[data-state=failed] .badge{border-color:rgba(248,81,73,.5)}
.cf[data-state=failed] .label{color:#ff9b94}
.cf[data-state=offline] .hex,.cf[data-state=connecting] .hex{fill:var(--dim)}
.cf.dragging{transition:none}
.cf.dragging .badge{cursor:grabbing;transform:scale(1.06);border-color:var(--accent);
box-shadow:0 0 0 1px rgba(0,0,0,.7),0 0 0 6px rgba(255,122,61,.14),0 22px 48px rgba(0,0,0,.6)}
@keyframes cf-sweep{from{background-position:-100% 0}to{background-position:200% 0}}
@keyframes cf-heat{50%{box-shadow:0 0 16px 1px rgba(255,122,61,.55)}}
@keyframes cf-flicker{to{transform:scale(.86,.8)}}

.panel{width:min(340px,calc(100vw - 2 * var(--gap)));background:var(--bg-1);border:1px solid var(--border-2);border-radius:16px;
box-shadow:0 0 0 1px rgba(0,0,0,.7),0 24px 60px rgba(0,0,0,.6);overflow:hidden;cursor:auto;animation:cf-rise .22s var(--ease)}
.cf[data-corner=tl] .panel,.cf[data-corner=tr] .panel{animation-name:cf-drop}
@keyframes cf-rise{from{opacity:0;transform:translateY(6px) scale(.98)}}
@keyframes cf-drop{from{opacity:0;transform:translateY(-6px) scale(.98)}}
.head{display:flex;align-items:center;gap:10px;padding:12px 14px;border-bottom:1px solid var(--border)}
.head .logo{width:20px;height:20px}
.head strong{font-weight:600;font-size:14px;letter-spacing:-.01em}
.pill{padding:1px 8px;border:1px solid var(--border-2);border-radius:999px;color:var(--muted);font-size:11.5px;font-weight:500}
.chip{display:inline-flex;align-items:center;gap:7px;margin-left:auto;padding:3px 10px 3px 8px;border:1px solid var(--border-2);
border-radius:999px;color:var(--tone);font-size:12px;font-weight:500}
.hero{padding:18px 16px 16px;border-bottom:1px solid var(--border);background-color:var(--bg);
background-image:radial-gradient(#222 1px,transparent 1px);background-size:18px 18px}
.big{margin:0;font-size:22px;font-weight:600;letter-spacing:-.035em;line-height:1.15}
.big em{font-style:normal;color:var(--tone)}
.sub{margin:6px 0 0;color:var(--muted);font-size:13px}
.sub code{color:var(--text);font:12px var(--mono)}
.bars{display:flex;align-items:flex-end;gap:3px;height:34px;margin-top:16px}
.bars span{flex:1;max-width:14px;min-height:3px;border-radius:2px;background:var(--border-2);transition:background .2s}
.bars span.ok{background:rgba(124,196,250,.45)}
.bars span.ok.last{background:var(--ice)}
.bars span.bad{background:var(--error)}
.bars span:hover{background:var(--text)}
.bars-label{display:flex;justify-content:space-between;margin:6px 0 0;color:var(--dim);font:11px var(--mono)}
.rows{padding:4px 0}
.row{display:flex;align-items:center;gap:12px;padding:8px 16px}
.row + .row{border-top:1px solid var(--border)}
.k{flex:none;width:64px;color:var(--muted);font-size:12.5px}
.v{min-width:0;margin-left:auto;color:var(--text);font:12.5px var(--mono);text-align:right;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.foot{display:flex;align-items:center;gap:8px;padding:12px 14px;border-top:1px solid var(--border)}
.corners{display:grid;grid-template-columns:repeat(2,13px);grid-template-rows:repeat(2,9px);gap:4px;padding:5px 6px;
border:1px solid var(--border-2);border-radius:9px;background:var(--bg)}
.corners button{border-radius:3px;background:var(--border-2);transition:background .15s}
.corners button:hover{background:var(--muted)}
.corners button[aria-pressed=true]{background:var(--accent)}
.spacer{flex:1}
.btn{display:inline-flex;align-items:center;height:30px;padding:0 14px;border-radius:999px;font-size:13px;font-weight:500;
border:1px solid transparent;transition:background .15s,border-color .15s}
.btn.light{background:var(--text);color:#000}
.btn.light:hover{background:#cfcfcf}
.btn.dark{background:var(--bg-1);border-color:var(--border-2)}
.btn.dark:hover{background:var(--bg-2)}
.btn.danger{background:var(--error);color:#fff}
.btn.danger:hover{background:#ff6a63}
.tip{margin:0;padding:0 14px 12px;color:var(--dim);font-size:11.5px}
kbd{display:inline-block;padding:0 5px;border:1px solid var(--border-2);border-bottom-width:2px;border-radius:5px;
color:var(--muted);font:500 10.5px/16px var(--mono)}

.hints{position:fixed;inset:0;z-index:2147483645;pointer-events:none;animation:cf-fade .15s ease}
.hints i{position:absolute;width:132px;height:40px;border-radius:999px;border:1px dashed #3a3a3a;background:rgba(10,10,10,.35);
transition:border-color .15s,background .15s,box-shadow .15s}
.hints i.on{border:1px solid var(--accent);background:rgba(255,122,61,.08);box-shadow:0 0 0 5px rgba(255,122,61,.1)}
.hints [data-c=tl],.hints [data-c=bl]{left:calc(var(--gap) + env(safe-area-inset-left,0px))}
.hints [data-c=tr],.hints [data-c=br]{right:calc(var(--gap) + env(safe-area-inset-right,0px))}
.hints [data-c=tl],.hints [data-c=tr]{top:calc(var(--gap) + env(safe-area-inset-top,0px))}
.hints [data-c=bl],.hints [data-c=br]{bottom:calc(var(--gap) + env(safe-area-inset-bottom,0px))}

.overlay{position:fixed;inset:0;z-index:2147483647;display:flex;padding:clamp(12px,6vh,72px) clamp(12px,4vw,48px);
background:rgba(0,0,0,.72);-webkit-backdrop-filter:blur(6px);backdrop-filter:blur(6px);
color:var(--text);font:400 14px/1.5 var(--sans);-webkit-font-smoothing:antialiased;animation:cf-fade .18s ease}
@keyframes cf-fade{from{opacity:0}}
.sheet{position:relative;margin:0 auto;width:min(940px,100%);max-height:100%;display:flex;flex-direction:column;
background:var(--bg-1);border:1px solid var(--border-2);border-radius:16px;overflow:hidden;
box-shadow:0 0 0 1px rgba(0,0,0,.8),0 40px 100px rgba(0,0,0,.7);animation:cf-rise .28s var(--ease)}
.sheet::before{content:"";position:absolute;inset:0 0 auto;height:2px;background:linear-gradient(90deg,var(--error),var(--accent) 60%,transparent)}
.sheet-head{display:flex;align-items:center;gap:14px;padding:20px;border-bottom:1px solid var(--border);
background-color:var(--bg);background-image:radial-gradient(#1f1f1f 1px,transparent 1px);background-size:18px 18px}
.sheet-head .mark{width:40px;height:40px;border-radius:12px}
.sheet-head .logo{width:22px;height:22px}
.sheet-head .text{min-width:0;flex:1}
.title{margin:0;font-size:19px;font-weight:600;letter-spacing:-.03em;line-height:1.2}
.title em{font-style:normal;color:var(--error)}
.sheet-sub{margin:3px 0 0;color:var(--muted);font-size:13px}
.close{display:grid;place-items:center;flex:none;width:32px;height:32px;border-radius:999px;border:1px solid var(--border-2);
color:var(--muted);transition:background .15s,color .15s}
.close:hover{background:var(--bg-2);color:var(--text)}
.close svg{width:14px;height:14px}
.errors{display:grid;gap:12px;padding:16px;overflow:auto}
.err{border:1px solid var(--border);border-radius:12px;background:var(--bg);overflow:hidden}
.err-head{display:flex;flex-wrap:wrap;align-items:center;gap:6px 10px;padding:12px 16px}
.tag{padding:1px 9px;border:1px solid rgba(248,81,73,.4);border-radius:999px;background:rgba(248,81,73,.08);
color:#ff8f88;font:500 11.5px/18px var(--mono)}
.msg{color:var(--text);font-size:14px;font-weight:600;letter-spacing:-.01em;overflow-wrap:anywhere}
.loc{display:flex;align-items:center;gap:9px;padding:9px 16px;border-top:1px solid var(--border);background:var(--bg-1);
color:var(--muted);font:12.5px var(--mono);overflow-wrap:anywhere}
.file{flex:none;width:10px;height:12px;border:1.5px solid var(--dim);border-radius:2px}
pre{margin:0;padding:14px 16px;border-top:1px solid var(--border);overflow-x:auto;color:#e6e6e6;font:12.5px/1.7 var(--mono);tab-size:4}
pre .g{color:var(--dim)}
pre .m{color:var(--error)}
pre .n{color:var(--ice)}
pre .s{color:var(--accent)}
.sheet-foot{display:flex;align-items:center;gap:8px;padding:10px 20px;border-top:1px solid var(--border);color:var(--dim);font-size:12px}
.sheet-foot .btn{margin-left:auto;height:28px;font-size:12.5px}

@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
</style>
<div class="hints" hidden aria-hidden="true"><i data-c="tl"></i><i data-c="tr"></i><i data-c="bl"></i><i data-c="br"></i></div>
<div class="cf">
  <section class="panel" role="dialog" aria-label="Coldforge dev" hidden>
    <header class="head">${LOGO}<strong>Coldforge</strong><span class="pill">dev</span>
      <span class="chip"><i class="dot"></i><span class="chip-text"></span></span></header>
    <div class="hero">
      <p class="big"></p>
      <p class="sub"></p>
      <div class="bars-wrap"><div class="bars"></div><p class="bars-label"><span>Recent builds</span><span class="bars-range"></span></p></div>
    </div>
    <div class="rows">
      <div class="row"><span class="k">Route</span><span class="v route"></span></div>
      <div class="row"><span class="k">Changed</span><span class="v changed"></span></div>
      <div class="row"><span class="k">Server</span><span class="v server"></span></div>
    </div>
    <div class="foot">
      <div class="corners" role="group" aria-label="Badge position">
        ${Object.entries(CORNERS).map(([c, name]) => `<button data-act="corner" data-c="${c}" aria-label="${name}" title="${name}"></button>`).join("")}
      </div>
      <span class="spacer"></span>
      <button class="btn dark" data-act="hide">Hide</button>
      <button class="btn danger" data-act="errors" hidden>Show errors</button>
      <button class="btn light" data-act="reload">Reload</button>
    </div>
    <p class="tip">Drag the badge to any corner. <kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>D</kbd> hides it.</p>
  </section>
  <button class="badge" aria-expanded="false"><span class="mark">${LOGO}<span class="count" hidden></span></span>
    <span class="label"><i class="dot"></i><span class="label-text"></span><span class="time"></span></span></button>
</div>
<div class="overlay" hidden>
  <div class="sheet" role="dialog" aria-modal="true" aria-labelledby="cf-title">
    <header class="sheet-head"><span class="mark">${LOGO}</span>
      <div class="text"><h2 class="title" id="cf-title"></h2><p class="sheet-sub"></p></div>
      <button class="close" data-act="close" aria-label="Close"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 3l10 10M13 3 3 13" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg></button></header>
    <div class="errors"></div>
    <footer class="sheet-foot"><kbd>Esc</kbd> closes<button class="btn dark" data-act="copy">Copy output</button></footer>
  </div>
</div>`;

  const $ = (selector) => root.querySelector(selector);
  const ui = $(".cf");
  const badge = $(".badge");
  const panel = $(".panel");
  const overlay = $(".overlay");
  const hints = $(".hints");

  const el = (tag, className, text) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text != null) node.textContent = text;
    return node;
  };
  const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
  const duration = (ms) => (ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`);
  const ago = (at) => {
    const s = Math.max(0, Math.round((Date.now() - at) / 1000));
    if (s < 5) return "just now";
    if (s < 60) return `${s} s ago`;
    if (s < 3600) return `${Math.floor(s / 60)} min ago`;
    return `${Math.floor(s / 3600)} h ago`;
  };
  const reduced = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // --- Rendering ---

  function errorCount() {
    return failure ? failure.blocks.length : 0;
  }

  function badgeText() {
    switch (state) {
      case "building":
        return ["Building", ""];
      case "ready":
        return ["Ready", build ? duration(build.millis) : ""];
      case "failed":
        return errorCount() ? [plural(errorCount(), "error"), ""] : ["Not running", ""];
      case "offline":
        return ["Disconnected", ""];
      default:
        return ["Connecting", ""];
    }
  }

  function chipText() {
    return {
      building: "Building",
      ready: "Ready",
      failed: errorCount() ? "Failed" : "Stopped",
      offline: "Offline",
      connecting: "Connecting",
    }[state];
  }

  // The panel's headline, with the part in <em> shown in the state's colour.
  function headline() {
    const big = $(".big");
    const sub = $(".sub");
    big.replaceChildren();
    sub.replaceChildren();
    const code = (text) => el("code", "", text);
    switch (state) {
      case "building":
        big.append(el("em", "", "Building"), " a new version");
        if (changing) sub.append(code(changing), " changed");
        else sub.append("Starting up");
        break;
      case "ready":
        if (build) {
          big.append("Ready in ", el("em", "", duration(build.millis)));
          sub.append(`Built ${ago(build.at)} `);
          if (build.changed) sub.append("after ", code(build.changed), " changed");
          else sub.append("on startup");
        } else big.append(el("em", "", "Ready"));
        break;
      case "failed":
        if (errorCount()) {
          big.append("Build failed with ", el("em", "", plural(errorCount(), "error")));
          sub.append("The last good build still serves this page.");
        } else {
          big.append("The app is ", el("em", "", "not running"));
          sub.append("Save a file to start it again.");
        }
        break;
      case "offline":
        big.append(el("em", "", "Disconnected"));
        sub.append("coldforge dev stopped. Start it again and this page reconnects.");
        break;
      default:
        big.append(el("em", "", "Connecting"));
        sub.append("Waiting for coldforge dev.");
    }
  }

  function renderBars() {
    const bars = $(".bars");
    $(".bars-wrap").hidden = history.length === 0;
    if (!history.length) return;
    const max = Math.max(...history.filter((h) => h.ok).map((h) => h.millis), 1);
    bars.replaceChildren(
      ...history.map((h, i) => {
        const bar = el("span", h.ok ? "ok" : "bad");
        if (h.ok && i === history.length - 1) bar.classList.add("last");
        bar.style.height = h.ok ? `${Math.max(10, (h.millis / max) * 100)}%` : "100%";
        bar.title = h.ok ? `${duration(h.millis)}, ${ago(h.at)}` : `failed, ${ago(h.at)}`;
        return bar;
      }),
    );
    const ok = history.filter((h) => h.ok).map((h) => h.millis);
    $(".bars-range").textContent = ok.length
      ? `${duration(Math.min(...ok))} to ${duration(Math.max(...ok))}`
      : "";
  }

  function render() {
    ui.dataset.corner = corner;
    ui.dataset.state = state;
    ui.hidden = hidden;
    const flashing = state === "ready" && Date.now() < flashUntil;
    ui.classList.toggle("quiet", state === "ready" && !flashing);
    ui.classList.toggle("flash", flashing);

    const [text, time] = badgeText();
    $(".label-text").textContent = text;
    $(".time").textContent = time;
    const count = $(".count");
    count.hidden = !(state === "failed" && errorCount());
    count.textContent = errorCount() > 99 ? "99+" : String(errorCount());
    badge.setAttribute("aria-label", `Coldforge dev: ${text}${time ? " in " + time : ""}`);

    if (!panel.hidden) {
      $(".chip-text").textContent = chipText();
      headline();
      renderBars();
      $(".route").textContent = location.pathname + location.search;
      $(".route").title = $(".route").textContent;
      const changed = state === "building" ? changing : build && build.changed;
      $(".changed").textContent = changed || "nothing yet";
      $(".changed").title = changed || "";
      $(".server").textContent = location.host;
      $("[data-act=errors]").hidden = !failure;
      $("[data-act=reload]").hidden = Boolean(failure);
      for (const button of root.querySelectorAll("[data-act=corner]")) {
        button.setAttribute("aria-pressed", String(button.dataset.c === corner));
      }
    }
  }

  function setState(next) {
    state = next;
    render();
  }

  // --- Panel, overlay, hiding ---

  function openPanel() {
    panel.hidden = false;
    badge.setAttribute("aria-expanded", "true");
    render();
  }

  function closePanel() {
    panel.hidden = true;
    badge.setAttribute("aria-expanded", "false");
  }

  function showErrors() {
    if (!failure) return;
    closePanel();
    overlay.hidden = false;
    $(".close").focus();
  }

  function closeErrors() {
    if (overlay.hidden) return;
    overlay.hidden = true;
    if (!hidden) badge.focus({ preventScroll: true });
  }

  function setHidden(value) {
    hidden = value;
    save("sessionStorage", "hidden", value ? "1" : null);
    if (value) closePanel();
    render();
  }

  function remember(entry) {
    if (history.some((h) => h.at === entry.at)) return;
    history = [...history, entry].slice(-20);
    save("sessionStorage", "history", JSON.stringify(history));
  }

  // --- Compiler output ---

  // Split cargo's output into one block per error. Warnings and cargo's own summary lines
  // ("could not compile", "aborting due to") are left out.
  function parseErrors(message) {
    const blocks = [];
    let current = null;
    for (const line of message.split("\n")) {
      const head = /^(error|warning)(\[\w+\])?: (.*)$/.exec(line);
      if (head) {
        const summary = /^(could not compile|aborting due to)/.test(head[3]) || head[1] === "warning";
        current = summary ? null : { tag: head[1] + (head[2] || ""), message: head[3], at: "", lines: [] };
        if (current) blocks.push(current);
        continue;
      }
      if (!current) continue;
      const at = /^\s*--> (.*)$/.exec(line);
      if (at && !current.at) current.at = at[1];
      else current.lines.push(line);
    }
    for (const block of blocks) {
      while (block.lines.length && !block.lines[block.lines.length - 1].trim()) block.lines.pop();
    }
    return blocks;
  }

  // One line of a rustc snippet, coloured: the gutter dim, ^^^ markers red, notes and --- blue.
  function snippetLine(line) {
    const frag = document.createDocumentFragment();
    const gutter = /^(\s*\d*\s*\|)(.*)$/.exec(line);
    if (gutter) {
      frag.append(el("span", "g", gutter[1]));
      const rest = gutter[2];
      const mark = /^(\s*)([\^]+|[-]+)(.*)$/.exec(rest);
      if (mark) frag.append(mark[1], el("span", mark[2][0] === "^" ? "m" : "n", mark[2] + mark[3]));
      else frag.append(rest);
    } else if (/^\s*= (note|help)/.test(line)) {
      frag.append(el("span", "n", line));
    } else if (/^\s*\.\.\.\s*$/.test(line)) {
      frag.append(el("span", "g", line));
    } else {
      frag.append(line);
    }
    frag.append("\n");
    return frag;
  }

  function fillErrors() {
    const list = $(".errors");
    list.replaceChildren();
    const count = errorCount();
    const title = $(".title");
    title.replaceChildren();
    if (count) {
      title.append("Build failed with ", el("em", "", plural(count, "error")));
      $(".sheet-sub").textContent = "Fix it and save. The page reloads by itself.";
    } else {
      title.append("The app is ", el("em", "", "not running"));
      $(".sheet-sub").textContent = "Save a file to build and start it again.";
    }
    const blocks = count
      ? failure.blocks
      : [{ tag: "coldforge dev", message: failure.message.trim(), at: "", lines: [] }];
    for (const block of blocks) {
      const card = el("article", "err");
      const head = el("header", "err-head");
      head.append(el("span", "tag", block.tag), el("span", "msg", block.message));
      card.append(head);
      if (block.at) {
        const at = el("div", "loc");
        at.append(el("span", "file"), block.at);
        card.append(at);
      }
      if (block.lines.length) {
        const pre = el("pre");
        for (const line of block.lines) pre.append(snippetLine(line));
        card.append(pre);
      }
      list.append(card);
    }
  }

  // --- Dragging ---

  let drag = null;
  let dragged = false;

  const nearest = (x, y) => (y < innerHeight / 2 ? "t" : "b") + (x < innerWidth / 2 ? "l" : "r");

  function lightHint(c) {
    for (const hint of hints.children) hint.classList.toggle("on", hint.dataset.c === c);
  }

  // Move to `next` and glide there from where the badge is now.
  function moveTo(next) {
    const from = badge.getBoundingClientRect();
    corner = next;
    save("localStorage", "corner", next);
    ui.style.transition = "none";
    ui.style.transform = "";
    render();
    const to = badge.getBoundingClientRect();
    if (reduced()) {
      ui.style.transition = "";
      return;
    }
    ui.style.transform = `translate(${from.left - to.left}px, ${from.top - to.top}px)`;
    ui.getBoundingClientRect();
    ui.style.transition = "transform .45s cubic-bezier(.2,1.1,.3,1)";
    ui.style.transform = "";
    const done = () => {
      ui.style.transition = "";
    };
    ui.addEventListener("transitionend", done, { once: true });
  }

  badge.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    drag = { x: event.clientX, y: event.clientY, id: event.pointerId, active: false };
  });

  badge.addEventListener("pointermove", (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!drag.active) {
      if (Math.hypot(dx, dy) < 5) return;
      drag.active = true;
      badge.setPointerCapture(event.pointerId);
      closePanel();
      ui.classList.add("dragging");
      hints.hidden = false;
    }
    ui.style.transform = `translate(${dx}px, ${dy}px)`;
    lightHint(nearest(event.clientX, event.clientY));
  });

  const endDrag = (event, cancelled) => {
    if (!drag || event.pointerId !== drag.id) return;
    const was = drag;
    drag = null;
    if (!was.active) return;
    dragged = true;
    setTimeout(() => (dragged = false), 0);
    ui.classList.remove("dragging");
    hints.hidden = true;
    moveTo(cancelled ? corner : nearest(event.clientX, event.clientY));
  };
  badge.addEventListener("pointerup", (event) => endDrag(event, false));
  badge.addEventListener("pointercancel", (event) => endDrag(event, true));

  // --- Input ---

  badge.addEventListener("click", () => {
    if (dragged) return;
    if (state === "failed" && failure && panel.hidden) showErrors();
    else if (panel.hidden) openPanel();
    else closePanel();
  });

  root.addEventListener("click", (event) => {
    const button = event.target.closest && event.target.closest("[data-act]");
    if (!button) {
      if (event.target === overlay) closeErrors();
      return;
    }
    switch (button.dataset.act) {
      case "errors":
        return showErrors();
      case "close":
        return closeErrors();
      case "reload":
        return location.reload();
      case "hide":
        return setHidden(true);
      case "corner":
        return moveTo(button.dataset.c);
      case "copy":
        if (failure && navigator.clipboard) {
          navigator.clipboard.writeText(failure.message).then(
            () => {
              button.textContent = "Copied";
              setTimeout(() => (button.textContent = "Copy output"), 1500);
            },
            () => {},
          );
        }
        return;
    }
  });

  document.addEventListener("pointerdown", (event) => {
    if (!panel.hidden && !event.composedPath().includes(host)) closePanel();
  });

  window.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      if (!overlay.hidden) closeErrors();
      else if (!panel.hidden) closePanel();
    } else if (event.altKey && event.shiftKey && event.code === "KeyD") {
      event.preventDefault();
      setHidden(!hidden);
    }
  });

  window.addEventListener("resize", () => {
    if (!panel.hidden) render();
  });

  // Keep "2 min ago" current while the panel is open.
  setInterval(() => {
    if (!panel.hidden) render();
  }, 10000);

  // --- Events from coldforge dev ---

  const parse = (event) => {
    try {
      return JSON.parse(event.data);
    } catch {
      return null;
    }
  };

  const source = new EventSource(`${location.protocol}//${location.hostname}:${PORT}/_cf/dev`);
  source.addEventListener("reload", () => location.reload());
  source.addEventListener("building", (event) => {
    const data = parse(event) || {};
    changing = data.changed || null;
    buildingSince = Date.now();
    closeErrors();
    setState("building");
  });
  source.addEventListener("ready", (event) => {
    // Back after `coldforge dev` stopped: this page may come from an older build.
    if (wasOffline) return location.reload();
    build = parse(event);
    failure = null;
    closeErrors();
    if (build) {
      remember({ at: build.at, millis: build.millis, ok: true });
      // Show the timing for a moment right after a rebuild, then fold down to the mark.
      if (Date.now() - build.at < 10000) {
        flashUntil = Date.now() + 3500;
        clearTimeout(flashTimer);
        flashTimer = setTimeout(render, 3550);
      }
    }
    setState("ready");
  });
  source.addEventListener("failed", (event) => {
    const data = parse(event);
    const message = typeof data === "string" ? data : String(event.data);
    // A failure this tab saw happen, not one replayed on connect.
    if (state === "building" && buildingSince) {
      remember({ at: Date.now(), millis: Date.now() - buildingSince, ok: false });
    }
    failure = { message, blocks: parseErrors(message) };
    fillErrors();
    setState("failed");
    showErrors();
  });
  source.addEventListener("error", () => {
    if (source.readyState !== EventSource.OPEN) {
      wasOffline = wasOffline || state !== "connecting";
      setState("offline");
    }
  });

  const attach = () => (document.body || document.documentElement).append(host);
  // An enhanced form replaces the body, and the indicator with it: the same one goes back in.
  document.addEventListener("cf:swap", attach);
  attach();
  render();
})();
