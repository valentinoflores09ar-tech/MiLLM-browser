// MiLLM Browser — Chrome UI (v1.3 · Fase 1 RAM/CPU + Eco GPU + Multi-IA + Lienzo Vivo).
// Comunica con el núcleo Rust por IPC nativo de wry: window.ipc.postMessage(JSON).
// Rust responde invocando window.__millmRecv(evento).
(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const HAS_IPC = Boolean(window.ipc && typeof window.ipc.postMessage === "function");

  const SEARCH_ENGINES = {
    google: { label: "Google", short: "G", url: (q) => "https://www.google.com/search?q=" + encodeURIComponent(q) },
    youtube: { label: "YouTube", short: "YT", url: (q) => "https://www.youtube.com/results?search_query=" + encodeURIComponent(q) },
    duckduckgo: { label: "DuckDuckGo", short: "DDG", url: (q) => "https://duckduckgo.com/?q=" + encodeURIComponent(q) },
    github: { label: "GitHub", short: "GH", url: (q) => "https://github.com/search?q=" + encodeURIComponent(q) },
    wikipedia: { label: "Wikipedia", short: "W", url: (q) => "https://es.wikipedia.org/w/index.php?search=" + encodeURIComponent(q) },
    bing: { label: "Bing", short: "B", url: (q) => "https://www.bing.com/search?q=" + encodeURIComponent(q) }
  };
  const ENGINE_ORDER = ["google", "youtube", "duckduckgo", "github", "wikipedia", "bing"];

  const QUICK_PROVIDERS = {
    deepseek: { label: "DeepSeek", model: "deepseek-chat", endpoint: "https://api.deepseek.com/v1/chat/completions", keyHint: "API Key sk-... (platform.deepseek.com)", local: false },
    claude: { label: "Claude", model: "claude-3-7-sonnet-latest", endpoint: "https://api.anthropic.com/v1/messages", keyHint: "API Key sk-ant-... (console.anthropic.com)", local: false },
    openai: { label: "OpenAI", model: "gpt-4o-mini", endpoint: "https://api.openai.com/v1/chat/completions", keyHint: "API Key sk-... (platform.openai.com)", local: false },
    gemini: { label: "Gemini", model: "gemini-2.5-flash", endpoint: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", keyHint: "API Key AIza... (aistudio.google.com)", local: false },
    openrouter: { label: "OpenRouter", model: "openrouter/auto", endpoint: "https://openrouter.ai/api/v1/chat/completions", keyHint: "API Key sk-or-... (openrouter.ai)", local: false },
    groq: { label: "Groq", model: "llama-3.3-70b-versatile", endpoint: "https://api.groq.com/openai/v1/chat/completions", keyHint: "API Key gsk_... (console.groq.com)", local: false },
    mistral: { label: "Mistral", model: "mistral-small-latest", endpoint: "https://api.mistral.ai/v1/chat/completions", keyHint: "API Key de Mistral...", local: false },
    xai: { label: "Grok (xAI)", model: "grok-2-latest", endpoint: "https://api.x.ai/v1/chat/completions", keyHint: "API Key xai-...", local: false },
    "millm-studio": { label: "MiLLM Studio", model: "millm-local", endpoint: "http://127.0.0.1:7860/v1/chat/completions", keyHint: "Local 127.0.0.1:7860 (no requiere API Key)", local: true },
    ollama: { label: "Ollama", model: "qwen2.5-coder:7b", endpoint: "http://127.0.0.1:11434/v1/chat/completions", keyHint: "Local 127.0.0.1:11434 (no requiere API Key)", local: true },
    custom: { label: "Custom", model: "gpt-4o-mini", endpoint: "https://api.openai.com/v1/chat/completions", keyHint: "API Key del servidor compatible...", local: false, customEp: true }
  };

  const LOCAL_AI_PRESETS = {
    __local_millm__: { endpoint: "http://127.0.0.1:7860/v1/chat/completions", model: "millm-local" },
    __local_ollama__: { endpoint: "http://127.0.0.1:11434/v1/chat/completions", model: "qwen2.5-coder:7b" },
    __local_llama__: { endpoint: "http://127.0.0.1:8080/v1/chat/completions", model: "local-model" }
  };

  const VAULT_PRESETS = {
    deepseek: { id: "deepseek-main", provider: "deepseek", endpoint: "https://api.deepseek.com/v1/chat/completions", model: "deepseek-chat" },
    claude: { id: "claude-main", provider: "claude", endpoint: "https://api.anthropic.com/v1/messages", model: "claude-3-7-sonnet-latest" },
    openai: { id: "openai-main", provider: "openai", endpoint: "https://api.openai.com/v1/chat/completions", model: "gpt-4o-mini" },
    gemini: { id: "gemini-main", provider: "gemini", endpoint: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", model: "gemini-2.5-flash" },
    openrouter: { id: "openrouter-main", provider: "openrouter", endpoint: "https://openrouter.ai/api/v1/chat/completions", model: "openrouter/auto" },
    groq: { id: "groq-main", provider: "groq", endpoint: "https://api.groq.com/openai/v1/chat/completions", model: "llama-3.3-70b-versatile" },
    "millm-studio": { id: "millm-studio", provider: "millm-studio", endpoint: "http://127.0.0.1:7860/v1/chat/completions", model: "millm-local" },
    ollama: { id: "ollama-local", provider: "ollama", endpoint: "http://127.0.0.1:11434/v1/chat/completions", model: "qwen2.5-coder:7b" }
  };

  const CANVAS_PRESETS = {
    cyberpunk: {
      brand_title: "MiLLM Cyber",
      theme: {
        name: "Cyberpunk Neón",
        bg: "#090514",
        bg_top: "#06030d",
        bg_elev: "#120a24",
        surface: "#1c1136",
        ink: "#f5f0ff",
        accent: "#c084fc",
        accent2: "#22d3ee",
        compact_bar: false
      }
    },
    matrix: {
      brand_title: "MiLLM Matrix",
      theme: {
        name: "Matrix Terminal",
        bg: "#050b07",
        bg_top: "#030704",
        bg_elev: "#09140d",
        surface: "#0f2216",
        ink: "#e6ffee",
        accent: "#34d399",
        accent2: "#a3e635",
        compact_bar: false
      }
    },
    ocean: {
      brand_title: "MiLLM Océano",
      theme: {
        name: "Océano Profundo",
        bg: "#06101a",
        bg_top: "#040b12",
        bg_elev: "#0a1929",
        surface: "#10253b",
        ink: "#ecf6ff",
        accent: "#38bdf8",
        accent2: "#818cf8",
        compact_bar: false
      }
    },
    compact: {
      theme: {
        name: "Minimal Compacto",
        compact_bar: true
      }
    }
  };

  const DEFAULT_SHORTCUTS = [
    { label: "Google", url: "https://www.google.com", kind: "google" },
    { label: "YouTube", url: "https://www.youtube.com", kind: "yt" },
    { label: "GitHub", url: "https://github.com", kind: "gh" },
    { label: "Wikipedia", url: "https://es.wikipedia.org", kind: "wiki" },
    { label: "MiLLM Studio", url: "http://127.0.0.1:7860", kind: "millm" }
  ];

  const SAMPLE_WAT_OK = `(module
  (import "millm" "log_i32" (func $log (param i32)))
  (func (export "run") (result i32)
    i32.const 2026
    call $log
    i32.const 42
  )
)`;

  const SAMPLE_WAT_INFINITE = `(module
  (func (export "run") (result i32)
    (loop $inf
      br $inf
    )
    i32.const 0
  )
)`;

  const SVG_NS = "http://www.w3.org/2000/svg";

  function makeSvg(viewBox, w, h, paths, attrs) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", viewBox);
    svg.setAttribute("width", String(w));
    svg.setAttribute("height", String(h));
    svg.setAttribute("fill", (attrs && attrs.fill) || "none");
    svg.setAttribute("stroke", (attrs && attrs.fill) ? "none" : "currentColor");
    if (!(attrs && attrs.fill)) {
      svg.setAttribute("stroke-width", (attrs && attrs.sw) || "1.8");
      svg.setAttribute("stroke-linecap", "round");
      svg.setAttribute("stroke-linejoin", "round");
    }
    svg.setAttribute("aria-hidden", "true");
    paths.forEach((d) => {
      const p = document.createElementNS(SVG_NS, "path");
      p.setAttribute("d", d);
      svg.appendChild(p);
    });
    return svg;
  }

  function makeLockIcon() {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("width", "13");
    svg.setAttribute("height", "13");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.7");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    const r = document.createElementNS(SVG_NS, "rect");
    r.setAttribute("x", "3.2");
    r.setAttribute("y", "7");
    r.setAttribute("width", "9.6");
    r.setAttribute("height", "6.8");
    r.setAttribute("rx", "1.6");
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", "M5.3 7V5.2a2.7 2.7 0 0 1 5.4 0V7");
    svg.appendChild(r);
    svg.appendChild(p);
    return svg;
  }

  function makeSearchIcon() {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("width", "14");
    svg.setAttribute("height", "14");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.7");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    const c = document.createElementNS(SVG_NS, "circle");
    c.setAttribute("cx", "7");
    c.setAttribute("cy", "7");
    c.setAttribute("r", "4.3");
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", "M10.4 10.4L13.4 13.4");
    svg.appendChild(c);
    svg.appendChild(p);
    return svg;
  }

  function makeTileIconSvg(kind) {
    if (kind === "google") return makeSvg("0 0 20 20", 20, 20, ["M16.8 10.2h-6.6M15.4 6A6.8 6.8 0 1 0 16.8 10.2"], { sw: "2" });
    if (kind === "yt") return makeSvg("0 0 20 20", 20, 20, ["M17.2 6.3a2 2 0 0 0-1.4-1.4C14.5 4.5 10 4.5 10 4.5s-4.5 0-5.8.4a2 2 0 0 0-1.4 1.4A21 21 0 0 0 2.5 10c0 1.3.1 2.6.3 3.7a2 2 0 0 0 1.4 1.4c1.3.4 5.8.4 5.8.4s4.5 0 5.8-.4a2 2 0 0 0 1.4-1.4c.2-1.1.3-2.4.3-3.7 0-1.3-.1-2.6-.3-3.7zM8.5 12.3V7.7L12.6 10l-4.1 2.3z"], { fill: "currentColor" });
    if (kind === "gh") return makeSvg("0 0 20 20", 20, 20, ["M7.5 16.5v-2.4c0-.7.2-1.3.6-1.6-2-.2-4.1-1-4.1-4.4 0-1 .3-1.8.9-2.4-.1-.2-.4-1.1.1-2.4 0 0 .8-.2 2.5 1a8.6 8.6 0 0 1 4.6 0c1.7-1.2 2.5-1 2.5-1 .5 1.3.2 2.2.1 2.4.6.6.9 1.4.9 2.4 0 3.4-2.1 4.2-4.1 4.4.4.3.6 1 .6 1.8v2.2"], { sw: "1.8" });
    if (kind === "wiki") return makeSvg("0 0 20 20", 20, 20, ["M3 5.5l2.8 9 2.6-7.2L11 14.5l2.8-9M13.8 5.5H17M3 5.5h3"], { sw: "1.8" });
    if (kind === "millm") return makeSvg("0 0 20 20", 20, 20, ["M4 15.5V4.5l6 6.2 6-6.2v11"], { sw: "1.9" });
    return makeSvg("0 0 20 20", 20, 20, ["M10 3a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM3.6 10h12.8M10 3.3c1.9 1.9 2.9 4.2 2.9 6.7S11.9 14.8 10 16.7c-1.9-1.9-2.9-4.2-2.9-6.7S8.1 5.2 10 3.3z"], { sw: "1.6" });
  }

  const app = {
    tabs: [],
    activeTab: null,
    privateMode: false,
    safeMode: false,
    sleepAfterSecs: 120,
    maxLiveTabs: 3,
    searchEngine: "google",
    zoomPercent: 100,
    logs: [],
    modules: [],
    widgets: [],
    wasmModules: [],
    vault: { exists: false, unlocked: false, entries: [] },
    quickAi: { active_provider: "deepseek", providers: [] },
    perf: { gpu_mode: "eco", network_mode: "direct", builtin_shield: true, youtube_h264: false, youtube_lite: true, max_live_tabs: 3, restart_needed: false },
    panelOnly: false,
    detectedBrowsers: [],
    telemetry: null,
    history: [],
    downloads: [],
    bookmarks: [],
    bookmarksBarManual: null,
    findOpen: false,
    aiOpen: false,
    aiExpanded: false,
    aiBusy: false,
    chatHistory: [],
    canvasState: {},
    canvasUndoStack: [],
    settingsOpen: false,
    consoleOpen: false,
    activeSettingsTab: "privacy",
    loading: false
  };

  let toastTimer = null;
  let loadTimer = null;
  let layoutRaf = 0;
  let lastLayoutKey = "";
  let lastTabsSig = "";
  let lastBookmarksSig = "";
  let lastSuggestionsSig = "";

  function nowSec() { return Math.floor(Date.now() / 1000); }

  function send(msg) {
    if (!HAS_IPC) return false;
    try {
      window.ipc.postMessage(JSON.stringify(msg));
      return true;
    } catch (_) {
      return false;
    }
  }

  function dispatch(msg) {
    if (!send(msg)) demoDispatch(msg);
  }

  function showToast(text, isError) {
    const el = $("toastBanner");
    const txt = $("toastText");
    if (!el || !txt) return;
    txt.textContent = text || "";
    el.classList.toggle("error", Boolean(isError));
    el.classList.remove("hidden");
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.add("hidden"), isError ? 5500 : 3000);
  }

  function setLoading(on) {
    app.loading = Boolean(on);
    const bar = $("loadBar");
    if (bar) bar.classList.toggle("hidden", !app.loading);
    if (loadTimer) { clearTimeout(loadTimer); loadTimer = null; }
    if (app.loading) {
      loadTimer = setTimeout(() => setLoading(false), 6000);
    }
  }

  function activeTab() {
    return app.tabs.find((t) => t.id === app.activeTab) || null;
  }

  function isWebTab(tab) {
    return Boolean(tab && tab.url && tab.url !== "millm://newtab" && !tab.sleeping && tab.lifecycle !== "discarded");
  }

  // --------------------------------------------------- layout Multi-WebView

  function syncLayout() {
    if (layoutRaf) return;
    layoutRaf = requestAnimationFrame(() => {
      layoutRaf = 0;
      const topEl = $("chromeTop");
      const top = Math.ceil(topEl ? topEl.getBoundingClientRect().height : 84);
      const cur = activeTab();
      const contentVisible = !app.settingsOpen && !app.consoleOpen && !app.aiExpanded;
      const showingWeb = isWebTab(cur) && contentVisible;
      const key = top + "|" + (contentVisible ? 1 : 0) + "|" + (showingWeb ? 1 : 0);
      if (key === lastLayoutKey) return;
      lastLayoutKey = key;
      document.documentElement.style.setProperty("--chrome-top-h", top + "px");
      document.body.classList.toggle("web-active", showingWeb);
      send({
        type: "set_layout",
        top,
        bottom: 0,
        content_visible: contentVisible
      });
    });
  }

  function fmtTime(ts) {
    const d = new Date(Number(ts || 0) * 1000);
    try { return d.toLocaleTimeString("es-AR", { hour12: false }); } catch (_) { return d.toLocaleTimeString(); }
  }

  function setMsg(id, text, isError) {
    const el = $(id);
    if (!el) return;
    el.textContent = text || "";
    el.classList.toggle("error", Boolean(isError));
  }

  // --------------------------------------------------- Buscadores y Accesos

  function renderSearchEngineUi() {
    const info = SEARCH_ENGINES[app.searchEngine] || SEARCH_ENGINES.google;
    const cycleBtn = $("btnEngineCycle");
    if (cycleBtn) {
      cycleBtn.textContent = info.short;
      cycleBtn.title = "Buscador: " + info.label + " (clic para alternar · !g !yt !ddg !gh !w)";
    }
    const omni = $("omnibox");
    if (omni) {
      omni.placeholder = "Buscar en " + info.label + " o escribir URL (Ctrl+L · !yt !gh !ddg)";
    }
    const hero = $("newTabSearchInput");
    if (hero) {
      hero.placeholder = "Buscá en " + info.label + " o escribí una dirección web...";
    }
    const sel = $("searchEngineSelect");
    if (sel && sel.value !== app.searchEngine) sel.value = app.searchEngine;
    document.querySelectorAll(".epill").forEach((b) => {
      b.classList.toggle("active", b.dataset.engine === app.searchEngine);
    });
  }

  function renderShortcuts() {
    const grid = $("shortcutGrid");
    if (!grid) return;
    grid.textContent = "";
    const extras = Array.isArray(app.canvasState.add_shortcuts) ? app.canvasState.add_shortcuts : [];
    const merged = DEFAULT_SHORTCUTS.slice();
    extras.forEach((sc) => {
      if (sc && sc.url && sc.label && !merged.some((m) => m.url === sc.url)) {
        merged.push({ label: sc.label, url: sc.url, kind: "custom" });
      }
    });
    merged.slice(0, 10).forEach((item) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "shortcut-tile";
      btn.title = item.url;
      btn.dataset.navUrl = item.url;
      const iconWrap = document.createElement("span");
      iconWrap.className = "tile-icon tile-" + (item.kind || "custom");
      iconWrap.appendChild(makeTileIconSvg(item.kind));
      const lbl = document.createElement("span");
      lbl.className = "tile-label";
      lbl.textContent = item.label;
      btn.appendChild(iconWrap);
      btn.appendChild(lbl);
      grid.appendChild(btn);
    });
  }

  function updateOmniboxSuggestions() {
    const dl = $("omniSuggestions");
    if (!dl) return;
    const sig = app.bookmarks.map((b) => b.url).join(",") + "|" + app.history.slice(0, 25).map((h) => h.url).join(",");
    if (sig === lastSuggestionsSig) return;
    lastSuggestionsSig = sig;
    dl.textContent = "";
    const seen = new Set();
    const pushUrl = (url, title) => {
      if (!url || seen.has(url) || !url.startsWith("http")) return;
      seen.add(url);
      const opt = document.createElement("option");
      opt.value = url;
      if (title) opt.label = title;
      dl.appendChild(opt);
    };
    app.bookmarks.forEach((b) => pushUrl(b.url, "★ " + (b.title || b.url)));
    app.history.slice(0, 25).forEach((h) => pushUrl(h.url, h.title || h.url));
  }

  // --------------------------------------------------------- Marcadores UI

  function isCurrentTabBookmarked() {
    const cur = activeTab();
    return Boolean(cur && cur.url && app.bookmarks.some((b) => b.url === cur.url));
  }

  function renderBookmarks() {
    const star = $("btnBookmark");
    if (star) {
      const active = isCurrentTabBookmarked();
      star.classList.toggle("bookmarked", active);
      star.setAttribute("aria-pressed", active ? "true" : "false");
      star.title = active ? "Quitar de marcadores (Ctrl+D)" : "Guardar en marcadores (Ctrl+D)";
    }

    const bar = $("bookmarksBar");
    if (!bar) return;
    const showBar = app.bookmarksBarManual !== null
      ? app.bookmarksBarManual
      : (typeof app.canvasState.bookmarks_bar === "boolean"
        ? app.canvasState.bookmarks_bar
        : app.bookmarks.length > 0);

    const visible = showBar && app.bookmarks.length > 0;
    const sig = (visible ? "1" : "0") + "|" + app.bookmarks.map((b) => b.url + ":" + (b.title || "")).join("\n");
    if (sig === lastBookmarksSig) {
      updateOmniboxSuggestions();
      return;
    }
    lastBookmarksSig = sig;
    bar.classList.toggle("hidden", !visible);
    bar.textContent = "";
    app.bookmarks.forEach((bm) => {
      const chip = document.createElement("div");
      chip.className = "bm-item";
      const open = document.createElement("button");
      open.type = "button";
      open.className = "bm-open";
      open.dataset.bmOpen = bm.url;
      open.textContent = bm.title || bm.url.replace(/^https?:\/\//, "");
      open.title = bm.url;

      const rm = document.createElement("button");
      rm.type = "button";
      rm.className = "bm-remove";
      rm.dataset.bmRemove = bm.url;
      rm.textContent = "×";
      rm.title = "Quitar marcador";
      chip.appendChild(open);
      chip.appendChild(rm);
      bar.appendChild(chip);
    });
    updateOmniboxSuggestions();
    syncLayout();
  }

  // ------------------------------------------------ Lienzo Vivo (Temas/UI)

  function hexToSoftRgba(hex, alpha) {
    const h = String(hex || "").trim();
    if (/^#[0-9a-fA-F]{6}$/.test(h)) {
      const r = parseInt(h.slice(1, 3), 16);
      const g = parseInt(h.slice(3, 5), 16);
      const b = parseInt(h.slice(5, 7), 16);
      return "rgba(" + r + ", " + g + ", " + b + ", " + alpha + ")";
    }
    return null;
  }

  function renderCanvasDom() {
    const st = app.canvasState || {};
    const th = st.theme || {};
    const root = document.documentElement;
    const setOrClear = (cssVar, val) => {
      if (val) root.style.setProperty(cssVar, val);
      else root.style.removeProperty(cssVar);
    };
    setOrClear("--bg", th.bg);
    setOrClear("--bg-top", th.bg_top);
    setOrClear("--bg-elev", th.bg_elev);
    setOrClear("--surface", th.surface);
    setOrClear("--ink", th.ink);
    setOrClear("--cyan", th.accent);
    setOrClear("--cyan-soft", th.accent ? hexToSoftRgba(th.accent, 0.16) : null);
    setOrClear("--orange", th.accent2);
    setOrClear("--orange-soft", th.accent2 ? hexToSoftRgba(th.accent2, 0.16) : null);

    document.body.classList.toggle("compact-chrome", Boolean(th.compact_bar));

    const customStyle = $("canvasCustomStyle");
    if (customStyle) customStyle.textContent = th.custom_css || "";

    const brandEl = $("brandTitleText");
    if (brandEl) brandEl.textContent = st.brand_title || "MiLLM Browser";

    const undoBtn = $("btnCanvasUndo");
    if (undoBtn) undoBtn.classList.toggle("hidden", app.canvasUndoStack.length === 0);

    renderShortcuts();
    renderBookmarks();
    syncLayout();
  }

  function applyCanvasPatch(patch, opts) {
    if (!patch || typeof patch !== "object") return;
    const options = Object.assign({ persist: true, recordUndo: true }, opts || {});
    if (options.recordUndo) {
      app.canvasUndoStack.push(JSON.parse(JSON.stringify(app.canvasState || {})));
      if (app.canvasUndoStack.length > 10) app.canvasUndoStack.shift();
    }

    if (patch.reset) {
      app.canvasState = {};
      renderCanvasDom();
      if (options.persist) dispatch({ type: "canvas_reset" });
      return;
    }

    const next = JSON.parse(JSON.stringify(app.canvasState || {}));
    if (patch.brand_title) next.brand_title = patch.brand_title;
    if (typeof patch.bookmarks_bar === "boolean") next.bookmarks_bar = patch.bookmarks_bar;
    if (patch.theme && typeof patch.theme === "object") {
      next.theme = Object.assign({}, next.theme || {});
      Object.keys(patch.theme).forEach((k) => {
        if (patch.theme[k] !== null && patch.theme[k] !== undefined) {
          next.theme[k] = patch.theme[k];
        }
      });
    }
    if (Array.isArray(patch.add_shortcuts) && patch.add_shortcuts.length) {
      const list = Array.isArray(next.add_shortcuts) ? next.add_shortcuts : [];
      patch.add_shortcuts.forEach((sc) => {
        if (sc && sc.url && sc.label && !list.some((x) => x.url === sc.url)) {
          list.push({ label: sc.label, url: sc.url });
        }
      });
      next.add_shortcuts = list.slice(0, 10);
    }
    app.canvasState = next;

    if (patch.search_engine && SEARCH_ENGINES[patch.search_engine]) {
      setSearchEngine(patch.search_engine);
    }

    renderCanvasDom();
    if (options.persist) {
      dispatch({ type: "canvas_save", canvas_json: JSON.stringify(app.canvasState) });
    }
  }

  function undoCanvasChange() {
    if (!app.canvasUndoStack.length) return;
    app.canvasState = app.canvasUndoStack.pop() || {};
    renderCanvasDom();
    if (Object.keys(app.canvasState).length === 0) {
      dispatch({ type: "canvas_reset" });
    } else {
      dispatch({ type: "canvas_save", canvas_json: JSON.stringify(app.canvasState) });
    }
    showToast("Cambio de lienzo deshecho", false);
  }

  // --------------------------------------------------- Pestañas y Omnibox

  function renderTabs() {
    const strip = $("tabStrip");
    const newTabBtn = $("btnNewTab");
    const sig = app.activeTab + "|" + app.tabs.map((t) =>
      [t.id, t.url, t.title, t.lifecycle || (t.sleeping ? "discarded" : "active"), t.pinned ? 1 : 0, t.has_audio ? 1 : 0, t.private ? 1 : 0].join("~")
    ).join("\n");
    if (sig === lastTabsSig) {
      return;
    }
    lastTabsSig = sig;
    strip.textContent = "";
    app.tabs.forEach((tab) => {
      const lc = tab.lifecycle || (tab.sleeping ? "discarded" : (tab.id === app.activeTab ? "active" : "frozen"));
      const el = document.createElement("div");
      el.className = "tab" +
        (tab.id === app.activeTab ? " active" : "") +
        (lc === "discarded" ? " sleeping discarded" : (lc === "frozen" ? " frozen" : "")) +
        (tab.pinned ? " pinned" : "") +
        (tab.private ? " private" : "");
      el.dataset.tabId = tab.id;
      el.setAttribute("role", "tab");
      el.setAttribute("aria-selected", tab.id === app.activeTab ? "true" : "false");
      const lcLabel = lc === "discarded" ? "descartada · 0 MB" : (lc === "frozen" ? "congelada" : "activa");
      el.title = (tab.title || tab.url || "Nueva pestaña") + " (" + lcLabel + (tab.pinned ? " · fijada" : "") + ")";

      const dot = document.createElement("span");
      dot.className = "tab-dot";
      el.appendChild(dot);

      if (lc === "discarded") {
        const z = document.createElement("span");
        z.className = "tab-sleep";
        z.textContent = "0M";
        el.appendChild(z);
      } else if (tab.has_audio) {
        const a = document.createElement("span");
        a.className = "tab-sleep";
        a.textContent = "♪";
        el.appendChild(a);
      }

      const label = document.createElement("span");
      label.className = "tab-title";
      const displayTitle = tab.title && tab.title !== "Nueva pestaña"
        ? tab.title
        : (tab.url && tab.url !== "millm://newtab" ? tab.url.replace(/^https?:\/\//, "") : "Nueva pestaña");
      label.textContent = displayTitle;

      const pin = document.createElement("button");
      pin.type = "button";
      pin.className = "tab-pin";
      pin.dataset.pinTab = tab.id;
      pin.setAttribute("aria-label", tab.pinned ? "Desfijar pestaña" : "Fijar pestaña");
      pin.title = tab.pinned ? "Desfijar pestaña" : "Fijar pestaña (protege contra descarte)";
      pin.textContent = tab.pinned ? "●" : "○";

      const close = document.createElement("button");
      close.type = "button";
      close.className = "tab-close";
      close.dataset.closeTab = tab.id;
      close.setAttribute("aria-label", "Cerrar pestaña");
      close.title = app.tabs.length <= 1 ? "Cerrar navegador" : "Cerrar pestaña (Ctrl+W)";
      close.appendChild(makeSvg("0 0 12 12", 11, 11, ["M3 3l6 6M9 3l-6 6"], { sw: "1.7" }));

      el.appendChild(label);
      el.appendChild(pin);
      el.appendChild(close);
      strip.appendChild(el);
    });
    if (newTabBtn) strip.appendChild(newTabBtn);
    syncLayout();
  }

  function renderChrome() {
    const tab = activeTab();
    const omni = $("omnibox");
    if (document.activeElement !== omni) {
      omni.value = tab && tab.url !== "millm://newtab" ? tab.url : "";
    }
    const omniIcon = $("omniIcon");
    if (omniIcon) {
      omniIcon.textContent = "";
      const isHttps = Boolean(tab && tab.url.startsWith("https://"));
      omniIcon.classList.toggle("secure", isHttps);
      omniIcon.appendChild(isHttps ? makeLockIcon() : makeSearchIcon());
    }

    const zoomBtn = $("btnZoomReset");
    if (zoomBtn) {
      zoomBtn.textContent = app.zoomPercent + "%";
      zoomBtn.classList.toggle("hidden", app.zoomPercent === 100);
    }

    $("privatePill").classList.toggle("hidden", !app.privateMode);
    const privBtn = $("btnPrivate");
    privBtn.classList.toggle("active", app.privateMode);
    privBtn.setAttribute("aria-pressed", app.privateMode ? "true" : "false");

    const sleepSelect = $("sleepTimeoutSelect");
    if (sleepSelect && String(app.sleepAfterSecs) !== sleepSelect.value) {
      const opt = Array.from(sleepSelect.options).find((o) => Number(o.value) === app.sleepAfterSecs);
      if (opt) sleepSelect.value = opt.value;
    }

    const maxLiveSelect = $("maxLiveTabsSelect");
    if (maxLiveSelect && String(app.maxLiveTabs) !== maxLiveSelect.value) {
      const opt = Array.from(maxLiveSelect.options).find((o) => Number(o.value) === app.maxLiveTabs);
      if (opt) maxLiveSelect.value = opt.value;
    }

    renderSearchEngineUi();
    renderBookmarks();
    renderTabs();
  }

  // ------------------------------------------------ Multi-IA & Chat Drawer

  function activeQuickProviderEntry() {
    const id = (app.quickAi && app.quickAi.active_provider) || "deepseek";
    const list = (app.quickAi && Array.isArray(app.quickAi.providers)) ? app.quickAi.providers : [];
    return list.find((p) => p.provider === id) || null;
  }

  function renderQuickAi() {
    const activeId = (app.quickAi && app.quickAi.active_provider) || "deepseek";
    const list = (app.quickAi && Array.isArray(app.quickAi.providers)) ? app.quickAi.providers : [];
    const byId = Object.create(null);
    list.forEach((p) => { byId[p.provider] = p; });

    document.querySelectorAll(".ppill").forEach((btn) => {
      const pid = btn.dataset.qprov;
      const entry = byId[pid];
      const meta = QUICK_PROVIDERS[pid];
      btn.classList.toggle("active", pid === activeId);
      btn.classList.toggle("has-key", Boolean((entry && entry.has_key) || (meta && meta.local)));
    });

    const meta = QUICK_PROVIDERS[activeId] || QUICK_PROVIDERS.deepseek;
    const saved = byId[activeId];
    const modelInput = $("quickModelInput");
    const epInput = $("quickEndpointInput");
    const keyInput = $("quickApiKeyInput");
    const badge = $("quickKeyBadge");
    const clearBtn = $("btnQuickClearKey");

    if (modelInput && document.activeElement !== modelInput) {
      modelInput.value = (saved && saved.model) || meta.model;
    }
    if (epInput) {
      epInput.classList.toggle("hidden", !meta.customEp);
      if (document.activeElement !== epInput) {
        epInput.value = (saved && saved.endpoint) || meta.endpoint;
      }
    }
    if (keyInput) {
      keyInput.placeholder = (saved && saved.has_key)
        ? "Key guardada (" + saved.key_hint + ") · pegá otra para reemplazar"
        : meta.keyHint;
      keyInput.disabled = Boolean(meta.local);
    }
    if (badge) {
      if (meta.local) {
        badge.className = "module-state state-trusted";
        badge.textContent = "Local listo";
      } else if (saved && saved.has_key) {
        badge.className = "module-state state-trusted";
        badge.textContent = "Key " + saved.key_hint;
      } else {
        badge.className = "module-state state-trial";
        badge.textContent = "Falta API Key";
      }
    }
    if (clearBtn) {
      clearBtn.classList.toggle("hidden", !(saved && saved.has_key));
    }

    syncAiModuleSelect();
  }

  function syncAiModuleSelect() {
    const sel = $("aiProfileSelect");
    if (!sel) return;
    const prev = sel.value;
    sel.textContent = "";
    const addOpt = (val, label) => {
      const o = document.createElement("option");
      o.value = val;
      o.textContent = label;
      sel.appendChild(o);
    };
    const list = (app.quickAi && Array.isArray(app.quickAi.providers)) ? app.quickAi.providers : [];
    list.forEach((p) => {
      const meta = QUICK_PROVIDERS[p.provider];
      if (p.has_key) {
        addOpt("quick:" + p.provider, "IA configurada · " + ((meta && meta.label) || p.provider) + " (" + p.model + ")");
      }
    });
    if (app.vault.unlocked) {
      app.vault.entries.forEach((e) => {
        addOpt("vault:" + e.id, "Bóveda · " + e.id + " (" + e.provider + " · " + e.model + ")");
      });
    }
    Object.keys(QUICK_PROVIDERS).forEach((pid) => {
      if (!QUICK_PROVIDERS[pid].local && !list.some((p) => p.provider === pid && p.has_key)) {
        addOpt("quick:" + pid, QUICK_PROVIDERS[pid].label + " (configurar key en IA · Lienzo)");
      }
    });
    addOpt("__local_millm__", "Local: MiLLM Studio (127.0.0.1:7860)");
    addOpt("__local_ollama__", "Local: Ollama (127.0.0.1:11434)");
    addOpt("__local_llama__", "Local: llama.cpp (127.0.0.1:8080)");
    if (Array.from(sel.options).some((o) => o.value === prev)) sel.value = prev;
  }

  function closePanelIfNeeded() {
    if (app.panelOnly && !app.settingsOpen && !app.consoleOpen && !app.aiOpen) {
      dispatch({ type: "close_panel" });
    }
  }

  function setAiDrawer(open, expandOpt) {
    app.aiOpen = Boolean(open);
    if (!app.aiOpen) app.aiExpanded = false;
    else if (typeof expandOpt === "boolean") app.aiExpanded = expandOpt;

    const drawer = $("aiDrawer");
    const btn = $("btnAiCanvas");
    const expBtn = $("btnAiExpand");
    if (drawer) {
      drawer.classList.toggle("hidden", !app.aiOpen);
      drawer.classList.toggle("expanded", app.aiOpen && app.aiExpanded);
    }
    if (btn) {
      btn.classList.toggle("active", app.aiOpen);
      btn.setAttribute("aria-expanded", app.aiOpen ? "true" : "false");
    }
    if (expBtn) expBtn.textContent = app.aiExpanded ? "Compactar" : "Ampliar";

    if (app.aiOpen) {
      app.settingsOpen = false;
      app.consoleOpen = false;
      $("settingsPanel").classList.add("hidden");
      $("consolePanel").classList.add("hidden");
      dispatch({ type: "quick_ai_get" });
      renderChatMessages();
      setTimeout(() => {
        const entry = activeQuickProviderEntry();
        const activeId = (app.quickAi && app.quickAi.active_provider) || "deepseek";
        const meta = QUICK_PROVIDERS[activeId] || QUICK_PROVIDERS.deepseek;
        if (!meta.local && !(entry && entry.has_key)) {
          const ki = $("quickApiKeyInput");
          if (ki) ki.focus();
        } else {
          const ci = $("aiChatInput");
          if (ci) ci.focus();
        }
      }, 30);
    } else {
      closePanelIfNeeded();
    }
    syncLayout();
  }

  function renderChatMessages() {
    const box = $("aiChatMessages");
    if (!box) return;
    box.textContent = "";
    if (!app.chatHistory.length && !app.aiBusy) {
      const welcome = document.createElement("div");
      welcome.className = "chat-bubble assistant";
      welcome.textContent =
        "Elegí tu proveedor a la izquierda (DeepSeek, Claude, OpenAI, Gemini, OpenRouter o MiLLM Local), pegá su API Key una sola vez y pedime personalizar el diseño del navegador, analizar la página abierta o crear módulos web.";
      box.appendChild(welcome);
      return;
    }

    app.chatHistory.forEach((item) => {
      const bubble = document.createElement("div");
      bubble.className = "chat-bubble " + (item.role === "user" ? "user" : "assistant") + (item.isError ? " error" : "");
      bubble.textContent = item.content || "";

      if (item.canvasPatch) {
        const extra = document.createElement("div");
        extra.className = "chat-extra-box";
        const info = document.createElement("span");
        info.className = "muted";
        info.textContent = item.canvasApplied ? "Lienzo actualizado en vivo" : "Personalización de Lienzo lista";
        extra.appendChild(info);

        if (item.canvasApplied) {
          const undo = document.createElement("button");
          undo.type = "button";
          undo.className = "btn-mini";
          undo.textContent = "Deshacer";
          undo.addEventListener("click", () => undoCanvasChange());
          extra.appendChild(undo);
        } else {
          const applyBtn = document.createElement("button");
          applyBtn.type = "button";
          applyBtn.className = "btn-mini primary-mini";
          applyBtn.textContent = "Aplicar al Lienzo";
          applyBtn.addEventListener("click", () => {
            applyCanvasPatch(item.canvasPatch, { persist: true, recordUndo: true });
            item.canvasApplied = true;
            renderChatMessages();
          });
          extra.appendChild(applyBtn);
        }
        bubble.appendChild(extra);
      }

      if (item.moduleJson) {
        const extra = document.createElement("div");
        extra.className = "chat-extra-box";
        const title = document.createElement("strong");
        title.textContent = "Módulo: " + (item.moduleName || "Extensión MiLLM");
        const actBtn = document.createElement("button");
        actBtn.type = "button";
        actBtn.className = "btn-mini primary-mini";
        actBtn.textContent = "Instalar y Activar ahora";
        actBtn.addEventListener("click", () => {
          dispatch({ type: "install_and_activate_module", manifest_json: item.moduleJson });
          showToast("Módulo instalado y activado", false);
        });
        const trialBtn = document.createElement("button");
        trialBtn.type = "button";
        trialBtn.className = "btn-mini";
        trialBtn.textContent = "Guardar en Trial";
        trialBtn.addEventListener("click", () => {
          dispatch({ type: "install_module", manifest_json: item.moduleJson });
          showToast("Módulo guardado en cuarentena Trial", false);
        });
        extra.appendChild(title);
        extra.appendChild(actBtn);
        extra.appendChild(trialBtn);
        bubble.appendChild(extra);
      }
      box.appendChild(bubble);
    });

    if (app.aiBusy) {
      const pending = document.createElement("div");
      pending.className = "chat-bubble assistant muted";
      const pid = (app.quickAi && app.quickAi.active_provider) || "deepseek";
      const label = (QUICK_PROVIDERS[pid] && QUICK_PROVIDERS[pid].label) || pid;
      pending.textContent = "Consultando a " + label + "...";
      box.appendChild(pending);
    }
    box.scrollTop = box.scrollHeight;
  }

  function sendChatPrompt(rawText) {
    const text = String(rawText || "").trim();
    if (!text || app.aiBusy) return;
    const activeId = (app.quickAi && app.quickAi.active_provider) || "deepseek";
    const meta = QUICK_PROVIDERS[activeId] || QUICK_PROVIDERS.deepseek;
    const saved = activeQuickProviderEntry();

    // Si el usuario pegó la API Key en el campo pero olvidó tocar "Guardar", guardarla automáticamente.
    const pendingKey = $("quickApiKeyInput") ? $("quickApiKeyInput").value.trim() : "";
    if (pendingKey) {
      saveQuickProviderConfig();
    } else if (!meta.local && !(saved && saved.has_key) && HAS_IPC) {
      showToast("Pegá primero la API Key de " + meta.label + " a la izquierda (o elegí MiLLM Local).", true);
      const ki = $("quickApiKeyInput");
      if (ki) ki.focus();
      return;
    }

    app.chatHistory.push({ role: "user", content: text });
    if (app.chatHistory.length > 60) app.chatHistory.splice(0, app.chatHistory.length - 60);
    app.aiBusy = true;
    renderChatMessages();

    if (!HAS_IPC) {
      app.aiBusy = false;
      app.chatHistory.push({
        role: "assistant",
        content: "Modo vista previa local: aplicando tema Cyberpunk de demostración.",
        canvasPatch: CANVAS_PRESETS.cyberpunk,
        canvasApplied: true
      });
      applyCanvasPatch(CANVAS_PRESETS.cyberpunk, { persist: false, recordUndo: true });
      renderChatMessages();
      return;
    }

    const turns = app.chatHistory
      .filter((m) => !m.isError && (m.role === "user" || m.role === "assistant"))
      .slice(-12)
      .map((m) => ({ role: m.role, content: m.content }));

    dispatch({
      type: "ai_chat_send",
      provider: activeId,
      history: turns,
      include_page: Boolean($("chkAiReadPage") && $("chkAiReadPage").checked)
    });
  }

  function saveQuickProviderConfig() {
    const activeId = (app.quickAi && app.quickAi.active_provider) || "deepseek";
    const meta = QUICK_PROVIDERS[activeId] || QUICK_PROVIDERS.deepseek;
    const model = ($("quickModelInput").value || "").trim() || meta.model;
    const endpoint = meta.customEp
      ? (($("quickEndpointInput").value || "").trim() || meta.endpoint)
      : meta.endpoint;
    const keyVal = ($("quickApiKeyInput").value || "").trim();
    $("quickApiKeyInput").value = "";
    dispatch({
      type: "quick_ai_save",
      provider: activeId,
      endpoint,
      model,
      api_key: keyVal || null
    });
    showToast("Proveedor " + meta.label + " guardado", false);
  }

  // ----------------------------------------------------------------- consola

  function renderLogs() {
    const box = $("consoleLog");
    box.textContent = "";
    app.logs.forEach((entry) => {
      const row = document.createElement("div");
      row.className = "log-row log-" + (entry.level || "info");
      const time = document.createElement("span");
      time.className = "log-time";
      time.textContent = fmtTime(entry.ts_unix);
      const lvl = document.createElement("span");
      lvl.className = "log-level";
      lvl.textContent = String(entry.level || "info").toUpperCase();
      const msg = document.createElement("span");
      msg.className = "log-msg";
      msg.textContent = entry.message || "";
      row.appendChild(time);
      row.appendChild(lvl);
      row.appendChild(msg);
      box.appendChild(row);
    });
    box.scrollTop = box.scrollHeight;
  }

  function pushLog(entry) {
    if (!entry) return;
    app.logs.push({
      ts_unix: entry.ts_unix || nowSec(),
      level: entry.level || "info",
      message: String(entry.message || "")
    });
    if (app.logs.length > 200) app.logs.shift();
    if (app.consoleOpen) renderLogs();
  }

  function setConsole(open) {
    app.consoleOpen = Boolean(open);
    $("consolePanel").classList.toggle("hidden", !app.consoleOpen);
    if (app.consoleOpen) {
      app.settingsOpen = false;
      app.aiExpanded = false;
      $("settingsPanel").classList.add("hidden");
      $("aiDrawer").classList.remove("expanded");
      renderLogs();
    } else {
      closePanelIfNeeded();
    }
    syncLayout();
  }

  // ----------------------------------------------------- widgets de módulos

  function renderWidgets() {
    const box = $("moduleWidgets");
    box.textContent = "";
    app.widgets.forEach((w) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "widget-btn";
      btn.title = (w.module_id || "módulo") + " · " + (w.label || "Botón");
      btn.textContent = w.label || "Botón";
      btn.addEventListener("click", () => runWidgetAction(w.action || {}));
      box.appendChild(btn);
    });
  }

  function runWidgetAction(action) {
    if (!action || typeof action !== "object") return;
    if (action.type === "new_tab" && typeof action.url === "string") {
      setSettings(false);
      setConsole(false);
      dispatch({ type: "new_tab", url: action.url });
    } else if (action.type === "message") {
      const text = String(action.text || "");
      showToast(text, false);
      pushLog({ ts_unix: nowSec(), level: "info", message: text });
    } else if (action.type === "open_panel") {
      const title = String(action.title || "Módulo");
      const text = String(action.text || "");
      pushLog({ ts_unix: nowSec(), level: "info", message: title + ": " + text });
      setConsole(true);
    }
  }

  function copyToClipboard(text) {
    let ok = false;
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      ok = document.execCommand("copy");
      document.body.removeChild(ta);
    } catch (_) {
      ok = false;
    }
    if (!ok && navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).catch(() => {});
    }
  }

  // -------------------------------------------------- ajustes: tabs y render

  function switchSettingsTab(tabName) {
    app.activeSettingsTab = tabName;
    document.querySelectorAll(".stab").forEach((b) => {
      const active = b.dataset.stab === tabName;
      b.classList.toggle("active", active);
      b.setAttribute("aria-selected", active ? "true" : "false");
    });
    document.querySelectorAll(".stab-pane").forEach((p) => {
      p.classList.toggle("hidden", p.dataset.pane !== tabName);
    });
    if (!HAS_IPC) return;
    if (tabName === "modules") {
      dispatch({ type: "list_modules" });
      dispatch({ type: "vault_status" });
      dispatch({ type: "quick_ai_get" });
    } else if (tabName === "wasm") {
      dispatch({ type: "wasm_list" });
    } else if (tabName === "vault") {
      dispatch({ type: "vault_status" });
    } else if (tabName === "privacy") {
      dispatch({ type: "get_perf_settings" });
      dispatch({ type: "telemetry_get" });
      dispatch({ type: "get_history" });
    } else if (tabName === "backup") {
      dispatch({ type: "detect_browsers" });
    }
  }

  function setSettings(open, targetTab) {
    app.settingsOpen = Boolean(open);
    $("settingsPanel").classList.toggle("hidden", !app.settingsOpen);
    if (app.settingsOpen) {
      app.consoleOpen = false;
      app.aiExpanded = false;
      $("consolePanel").classList.add("hidden");
      $("aiDrawer").classList.remove("expanded");
      switchSettingsTab(targetTab || app.activeSettingsTab);
    } else {
      closePanelIfNeeded();
    }
    syncLayout();
  }

  function renderPerfSettings() {
    const p = app.perf;
    if (!p) return;
    if ($("gpuModeSelect")) $("gpuModeSelect").value = p.gpu_mode || "eco";
    if ($("networkModeSelect")) $("networkModeSelect").value = p.network_mode || "direct";
    if ($("chkBuiltinShield")) $("chkBuiltinShield").checked = Boolean(p.builtin_shield);
    if ($("chkYoutubeLite")) $("chkYoutubeLite").checked = p.youtube_lite !== false;
    if ($("chkYoutubeH264")) $("chkYoutubeH264").checked = Boolean(p.youtube_h264);
    if ($("maxLiveTabsSelect")) $("maxLiveTabsSelect").value = String(p.max_live_tabs || app.maxLiveTabs || 3);
    if ($("perfRestartBadge")) $("perfRestartBadge").classList.toggle("hidden", !p.restart_needed);
  }

  function savePerfSettings() {
    const maxLive = Number($("maxLiveTabsSelect") && $("maxLiveTabsSelect").value) || 3;
    app.maxLiveTabs = maxLive;
    dispatch({
      type: "set_perf_settings",
      gpu_mode: $("gpuModeSelect").value || "eco",
      network_mode: $("networkModeSelect").value || "direct",
      builtin_shield: Boolean($("chkBuiltinShield").checked),
      youtube_lite: Boolean(!$("chkYoutubeLite") || $("chkYoutubeLite").checked),
      youtube_h264: Boolean($("chkYoutubeH264") && $("chkYoutubeH264").checked),
      max_live_tabs: maxLive
    });
  }

  function renderDetectedBrowsers() {
    const box = $("detectedBrowsersList");
    if (!box) return;
    box.textContent = "";
    if (!app.detectedBrowsers.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Tocá «Detectar navegadores» para buscar perfiles locales (Chrome, Edge, Brave, Opera, Vivaldi, Firefox).";
      box.appendChild(p);
      return;
    }
    app.detectedBrowsers.forEach((b) => {
      const row = document.createElement("div");
      row.className = "history-row";
      const lbl = document.createElement("span");
      lbl.className = "history-url";
      const caps = [
        b.has_bookmarks ? "Marcadores" : null,
        b.has_history ? "Historial" : null,
        b.has_cookies ? "Cookies" : null
      ].filter(Boolean).join(" · ");
      lbl.textContent = b.name + " (" + (caps || "sin datos") + ")";
      lbl.title = b.profile_path;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "btn-mini primary-mini";
      btn.textContent = "Importar";
      btn.dataset.importBrowser = b.id;
      row.appendChild(lbl);
      row.appendChild(btn);
      box.appendChild(row);
    });
  }

  function moduleCard(m) {
    const card = document.createElement("article");
    card.className = "module-card";
    const head = document.createElement("div");
    head.className = "module-head";
    const name = document.createElement("strong");
    name.textContent = m.name || m.id;
    const state = document.createElement("span");
    state.className = "module-state " + (m.status === "trusted" ? "state-trusted" : "state-trial");
    state.textContent = m.status === "trusted" ? "Trusted" : "Trial";
    const meta = document.createElement("span");
    meta.className = "muted module-meta";
    meta.textContent = "v" + m.version + " · " + m.id + " · " + (m.enabled ? "activo" : "inactivo");
    head.appendChild(name);
    head.appendChild(state);
    head.appendChild(meta);
    card.appendChild(head);

    if (m.description) {
      const desc = document.createElement("p");
      desc.className = "module-desc";
      desc.textContent = m.description;
      card.appendChild(desc);
    }

    const perms = document.createElement("div");
    perms.className = "perms";
    const details = Array.isArray(m.permission_details) && m.permission_details.length
      ? m.permission_details
      : (m.permissions || []).map((p) => ({
          name: p,
          critical: (m.critical_permissions || []).includes(p),
          granted: !(m.critical_permissions || []).includes(p),
          description: ""
        }));
    details.forEach((pd) => {
      const chip = document.createElement("span");
      chip.className = "perm" + (pd.critical ? " perm-critical" : "");
      chip.textContent = pd.name + (!pd.granted ? " · no concedido" : "");
      if (pd.description) chip.title = pd.description;
      perms.appendChild(chip);
    });
    if (!details.length) {
      const none = document.createElement("span");
      none.className = "muted small";
      none.textContent = "Sin permisos declarados";
      perms.appendChild(none);
    }
    card.appendChild(perms);

    const actions = document.createElement("div");
    actions.className = "module-actions";
    const addBtn = (label, action, cls) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "btn-mini " + (cls || "");
      b.textContent = label;
      b.dataset.moduleId = m.id;
      b.dataset.moduleAction = action;
      actions.appendChild(b);
    };
    if (m.status !== "trusted") addBtn("Confirmar permisos (Trusted)", "promote", "primary-mini");
    else if (m.enabled) addBtn("Desactivar", "disable");
    else addBtn("Activar", "enable");
    addBtn("Revertir", "rollback");
    addBtn("Quitar", "remove", "danger-mini");
    card.appendChild(actions);
    return card;
  }

  function renderModules() {
    const box = $("moduleList");
    box.textContent = "";
    if (!app.modules.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Sin módulos instalados todavía.";
      box.appendChild(p);
      return;
    }
    app.modules.forEach((m) => box.appendChild(moduleCard(m)));
  }

  function renderVault() {
    const badge = $("vaultBadge");
    badge.className = "module-state " + (app.vault.unlocked ? "state-trusted" : "state-trial");
    badge.textContent = app.vault.unlocked
      ? "Desbloqueada (" + app.vault.entries.length + ")"
      : (app.vault.exists ? "Bloqueada" : "Sin crear");
    $("vaultEditor").classList.toggle("hidden", !app.vault.unlocked);
    syncAiModuleSelect();

    const list = $("vaultList");
    list.textContent = "";
    if (!app.vault.unlocked) return;
    if (!app.vault.entries.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Sin perfiles guardados todavía.";
      list.appendChild(p);
      return;
    }
    app.vault.entries.forEach((e) => {
      const card = document.createElement("article");
      card.className = "module-card";
      const head = document.createElement("div");
      head.className = "module-head";
      const title = document.createElement("strong");
      title.textContent = e.id;
      const prov = document.createElement("span");
      prov.className = "perm";
      prov.textContent = e.provider + " · " + e.model;
      const key = document.createElement("span");
      key.className = "muted module-meta";
      key.textContent = e.has_key ? "Key: " + e.key_hint : "Local";
      head.appendChild(title);
      head.appendChild(prov);
      head.appendChild(key);
      card.appendChild(head);
      const ep = document.createElement("p");
      ep.className = "muted module-info";
      ep.textContent = e.endpoint;
      card.appendChild(ep);
      const acts = document.createElement("div");
      acts.className = "module-actions";
      const useBtn = document.createElement("button");
      useBtn.type = "button";
      useBtn.className = "btn-mini primary-mini";
      useBtn.textContent = "Usar en Módulos";
      useBtn.addEventListener("click", () => {
        $("aiProfileSelect").value = "vault:" + e.id;
        switchSettingsTab("modules");
      });
      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn-mini danger-mini";
      delBtn.textContent = "Eliminar";
      delBtn.addEventListener("click", () => {
        if (window.confirm("¿Eliminar el perfil «" + e.id + "» de la bóveda?")) {
          dispatch({ type: "vault_delete_profile", id: e.id });
        }
      });
      acts.appendChild(useBtn);
      acts.appendChild(delBtn);
      card.appendChild(acts);
      list.appendChild(card);
    });
  }

  function renderWasm() {
    const box = $("wasmList");
    box.textContent = "";
    if (!app.wasmModules.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Sin módulos WASM registrados.";
      box.appendChild(p);
      return;
    }
    app.wasmModules.forEach((m) => {
      const card = document.createElement("article");
      card.className = "module-card";
      const head = document.createElement("div");
      head.className = "module-head";
      const title = document.createElement("strong");
      title.textContent = m.id;
      const badge = document.createElement("span");
      badge.className = "module-state " + (m.trust === "trusted" ? "state-trusted" : "state-trial");
      badge.textContent = m.trust === "trusted" ? "Trusted WASM" : "Trial";
      const meta = document.createElement("span");
      meta.className = "muted module-meta";
      meta.textContent = m.source_bytes + " bytes" + (m.trial_passed ? " · Trial OK" : "");
      head.appendChild(title);
      head.appendChild(badge);
      head.appendChild(meta);
      card.appendChild(head);
      if (m.last_report) {
        const r = m.last_report;
        const rep = document.createElement("p");
        rep.className = "module-info " + (r.verdict === "killed" ? "module-msg error" : "muted");
        rep.textContent = r.verdict === "passed"
          ? "OK · ret=" + r.return_code + " · fuel=" + r.fuel_consumed + "/" + r.fuel_limit + " · " + r.elapsed_ms + " ms"
          : "Watchdog detuvo: " + (r.kill_summary || "error");
        card.appendChild(rep);
      }
      const acts = document.createElement("div");
      acts.className = "module-actions";
      const runBtn = document.createElement("button");
      runBtn.type = "button";
      runBtn.className = "btn-mini primary-mini";
      runBtn.textContent = "Ejecutar";
      runBtn.addEventListener("click", () => {
        setMsg("wasmMsg", "Ejecutando «" + m.id + "»...", false);
        dispatch({
          type: "wasm_run",
          module_id: m.id,
          max_fuel: Number($("wasmFuel").value) || null,
          max_memory_mb: Number($("wasmMemMb").value) || null,
          timeout_ms: Number($("wasmTimeoutMs").value) || null
        });
      });
      acts.appendChild(runBtn);
      if (m.trust !== "trusted" && m.trial_passed) {
        const promBtn = document.createElement("button");
        promBtn.type = "button";
        promBtn.className = "btn-mini";
        promBtn.textContent = "Promover a Trusted";
        promBtn.addEventListener("click", () => dispatch({ type: "wasm_promote", module_id: m.id }));
        acts.appendChild(promBtn);
      }
      const rmBtn = document.createElement("button");
      rmBtn.type = "button";
      rmBtn.className = "btn-mini danger-mini";
      rmBtn.textContent = "Eliminar";
      rmBtn.addEventListener("click", () => dispatch({ type: "wasm_remove", module_id: m.id }));
      acts.appendChild(rmBtn);
      card.appendChild(acts);
      box.appendChild(card);
    });
  }

  function renderTelemetry() {
    const t = app.telemetry;
    if (!t) return;
    $("chkTelemetry").checked = Boolean(t.enabled);
    const badge = $("telemetryBadge");
    badge.className = "module-state " + (t.enabled ? "state-trusted" : "state-trial");
    badge.textContent = t.enabled ? "Activada" : "Desactivada";
    $("telemetryPreview").textContent = JSON.stringify(t.preview_report, null, 2);
  }

  function renderHistory() {
    const box = $("historyList");
    box.classList.remove("hidden");
    if ($("downloadsList")) $("downloadsList").classList.add("hidden");
    box.textContent = "";
    if (!app.history.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Sin entradas recientes.";
      box.appendChild(p);
      return;
    }
    app.history.forEach((item) => {
      const row = document.createElement("div");
      row.className = "history-row";
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "history-url";
      btn.textContent = (item.title ? item.title + " — " : "") + item.url;
      btn.title = item.url;
      btn.dataset.historyUrl = item.url;
      const ts = document.createElement("span");
      ts.className = "muted small";
      ts.textContent = fmtTime(item.visited_at);
      row.appendChild(btn);
      row.appendChild(ts);
      box.appendChild(row);
    });
    updateOmniboxSuggestions();
  }

  function renderDownloads() {
    const box = $("downloadsList");
    if (!box) return;
    $("historyList").classList.add("hidden");
    box.classList.remove("hidden");
    box.textContent = "";
    if (!app.downloads.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Sin descargas registradas.";
      box.appendChild(p);
      return;
    }
    app.downloads.forEach((d) => {
      const row = document.createElement("div");
      row.className = "history-row";
      const lbl = document.createElement("span");
      lbl.className = "history-url";
      lbl.textContent = (d.file_path ? d.file_path + " · " : "") + d.url;
      const st = document.createElement("span");
      st.className = "muted small";
      st.textContent = d.state;
      row.appendChild(lbl);
      row.appendChild(st);
      box.appendChild(row);
    });
  }

  function setFindBar(open) {
    app.findOpen = Boolean(open);
    const bar = $("findBar");
    if (!bar) return;
    bar.classList.toggle("hidden", !app.findOpen);
    if (app.findOpen) {
      setTimeout(() => {
        const inp = $("findInput");
        if (inp) { inp.focus(); inp.select(); }
      }, 20);
    }
    syncLayout();
  }

  // ----------------------------------------------------- eventos del núcleo

  function snapshot(ev) {
    app.tabs = Array.isArray(ev.tabs) ? ev.tabs : [];
    app.activeTab = ev.active_tab || (app.tabs[0] ? app.tabs[0].id : null);
    app.privateMode = Boolean(ev.private_mode);
    app.safeMode = Boolean(ev.safe_mode);
    if (typeof ev.sleep_after_secs === "number") app.sleepAfterSecs = ev.sleep_after_secs;
    if (typeof ev.max_live_tabs === "number") app.maxLiveTabs = ev.max_live_tabs;
    if (typeof ev.search_engine === "string" && SEARCH_ENGINES[ev.search_engine]) {
      app.searchEngine = ev.search_engine;
    }
    const cur = activeTab();
    if (cur && cur.url && cur.url !== "millm://newtab" && cur.title && cur.title !== "Nueva pestaña") {
      setLoading(false);
    }
    renderChrome();
  }

  window.__millmRecv = (ev) => {
    if (!ev || typeof ev !== "object") return;
    switch (ev.event) {
      case "state_snapshot":
        snapshot(ev);
        break;
      case "logs":
        (ev.entries || []).forEach(pushLog);
        break;
      case "log":
        pushLog(ev.entry);
        break;
      case "navigate":
        app.tabs = app.tabs.map((t) =>
          t.id === ev.tab_id ? Object.assign({}, t, { url: ev.url, sleeping: false, lifecycle: "active" }) : t
        );
        setLoading(ev.url && ev.url !== "millm://newtab");
        renderChrome();
        break;
      case "memory_stats": {
        const meter = $("btnRamMeter");
        if (meter) {
          const ramMb = Math.round(Number(ev.total_ram_mb) || 0);
          const live = Number(ev.live_tabs) || 0;
          const frozen = Number(ev.frozen_tabs) || 0;
          const discarded = Number(ev.discarded_tabs) || 0;
          const procs = Number(ev.process_count) || 1;
          const blocked = Number(ev.blocked_requests) || 0;
          meter.textContent = "RAM " + ramMb + " MB · " + live + "/" + app.maxLiveTabs;
          meter.title =
            "Procesos: " + procs +
            " · Vivas: " + live +
            " · Congeladas: " + frozen +
            " · Descartadas (0 MB): " + discarded +
            " · Bloqueados: " + blocked +
            " · Clic para recortar RAM";
        }
        break;
      }
      case "proxy_info": {
        const countEl = $("shieldCount");
        if (countEl) countEl.textContent = String(ev.rules || 0);
        const btn = $("btnShield");
        if (btn) {
          if (ev.address === "nativo-quic") {
            btn.title = "Escudo Nativo QUIC activo · " + ev.rules + " reglas";
          } else if (ev.address === "desactivado") {
            btn.title = "Escudo desactivado";
          } else {
            btn.title = "Proxy TCP activo · " + ev.rules + " reglas";
          }
        }
        break;
      }
      case "history_list":
        app.history = Array.isArray(ev.items) ? ev.items : [];
        renderHistory();
        break;
      case "downloads_list":
        app.downloads = Array.isArray(ev.items) ? ev.items : [];
        renderDownloads();
        break;
      case "bookmarks_list":
        app.bookmarks = Array.isArray(ev.items) ? ev.items : [];
        renderBookmarks();
        break;
      case "perf_settings":
        app.perf = ev.settings || app.perf;
        renderPerfSettings();
        break;
      case "zoom_changed":
        app.zoomPercent = Number(ev.percent) || 100;
        renderChrome();
        break;
      case "quick_ai_status":
        app.quickAi = ev.status || app.quickAi;
        renderQuickAi();
        break;
      case "ai_chat_response": {
        app.aiBusy = false;
        if (!ev.ok) {
          app.chatHistory.push({
            role: "assistant",
            content: "Error: " + String(ev.error || "No se pudo completar la consulta."),
            isError: true
          });
          if (app.chatHistory.length > 60) app.chatHistory.splice(0, app.chatHistory.length - 60);
          renderChatMessages();
          break;
        }
        const res = ev.result || {};
        const autoApply = Boolean($("chkAiAutoCanvas") && $("chkAiAutoCanvas").checked);
        let applied = false;
        if (res.canvas_patch && autoApply) {
          applyCanvasPatch(res.canvas_patch, { persist: true, recordUndo: true });
          applied = true;
        }
        app.chatHistory.push({
          role: "assistant",
          content: res.reply || "Listo.",
          canvasPatch: res.canvas_patch || null,
          canvasApplied: applied,
          moduleJson: res.module_manifest_json || null,
          moduleName: res.module_name || null
        });
        if (app.chatHistory.length > 60) app.chatHistory.splice(0, app.chatHistory.length - 60);
        renderChatMessages();
        break;
      }
      case "canvas_state":
        if (ev.canvas_json) {
          try {
            app.canvasState = JSON.parse(ev.canvas_json) || {};
          } catch (_) {
            app.canvasState = {};
          }
        } else {
          app.canvasState = {};
        }
        renderCanvasDom();
        break;
      case "modules_snapshot":
        app.modules = Array.isArray(ev.modules) ? ev.modules : [];
        renderModules();
        break;
      case "ui_widgets":
        app.widgets = Array.isArray(ev.widgets) ? ev.widgets : [];
        renderWidgets();
        break;
      case "module_error":
        setMsg("moduleMsg", String(ev.message || "Error en módulos."), true);
        showToast(String(ev.message || "Error en módulos."), true);
        break;
      case "prompt_guide":
        copyToClipboard(String(ev.text || ""));
        setMsg("moduleMsg", "Prompt Guía copiado al portapapeles.", false);
        showToast("Prompt Guía copiado", false);
        break;
      case "vault_status":
        app.vault = ev.status || { exists: false, unlocked: false, entries: [] };
        setMsg("vaultMsg", app.vault.unlocked ? "Bóveda lista." : "Bóveda bloqueada.", false);
        renderVault();
        break;
      case "vault_error":
        setMsg("vaultMsg", String(ev.message || "Error en la bóveda."), true);
        break;
      case "ai_generate_status":
        setMsg("aiMsg", String(ev.message || ""), !ev.ok);
        if (ev.manifest_json) $("moduleJson").value = ev.manifest_json;
        break;
      case "backup_status":
        setMsg("backupMsg", String(ev.message || ""), !ev.ok);
        break;
      case "file_picked":
        if (ev.target_id && $(ev.target_id)) {
          $(ev.target_id).value = String(ev.path || "");
        }
        break;
      case "open_panel":
        app.panelOnly = true;
        document.body.classList.add("panel-only");
        // Asignar flags antes de ocultar los otros paneles para evitar disparar close_panel por error.
        app.settingsOpen = ev.panel !== "ai" && ev.panel !== "console";
        app.consoleOpen = ev.panel === "console";
        app.aiOpen = ev.panel === "ai";
        if (ev.panel === "ai") {
          $("settingsPanel").classList.add("hidden");
          $("consolePanel").classList.add("hidden");
          setAiDrawer(true, true);
        } else if (ev.panel === "console") {
          $("settingsPanel").classList.add("hidden");
          $("aiDrawer").classList.add("hidden");
          setConsole(true);
        } else {
          $("consolePanel").classList.add("hidden");
          $("aiDrawer").classList.add("hidden");
          setSettings(true, ev.tab || "privacy");
        }
        break;
      case "detected_browsers":
        app.detectedBrowsers = Array.isArray(ev.browsers) ? ev.browsers : [];
        renderDetectedBrowsers();
        break;
      case "migration_status":
        setMsg("migrationMsg", String(ev.message || ""), !ev.ok);
        showToast(String(ev.message || ""), !ev.ok);
        break;
      case "wasm_snapshot":
        app.wasmModules = Array.isArray(ev.modules) ? ev.modules : [];
        renderWasm();
        break;
      case "wasm_run_report": {
        const r = ev.report;
        if (r) {
          const msg = r.verdict === "passed"
            ? "OK «" + r.module_id + "»: ret=" + r.return_code + " · fuel=" + r.fuel_consumed
            : "Watchdog detuvo «" + r.module_id + "»: " + (r.kill_summary || "límite excedido");
          setMsg("wasmMsg", msg, r.verdict !== "passed");
        }
        break;
      }
      case "wasm_error":
        setMsg("wasmMsg", String(ev.message || "Error en sandbox WASM."), true);
        break;
      case "telemetry_status":
        app.telemetry = ev.status || null;
        renderTelemetry();
        break;
      case "feedback_ready":
        if (ev.link && ev.link.markdown) {
          copyToClipboard(ev.link.markdown);
          setMsg("fbMsg", "Plantilla copiada al portapapeles.", false);
        }
        break;
      case "error":
        setLoading(false);
        app.aiBusy = false;
        pushLog({ ts_unix: nowSec(), level: "error", message: ev.message });
        showToast(String(ev.message || "Error"), true);
        break;
      default:
        break;
    }
  };

  // -------------------------------------------------------------- modo demo

  function demoDispatch(msg) {
    if (msg.type === "get_state") {
      if (!app.tabs.length) {
        app.tabs.push({ id: "tab-1", url: "millm://newtab", title: "Nueva pestaña", sleeping: false, private: false });
        app.activeTab = "tab-1";
      }
      snapshot({ tabs: app.tabs, active_tab: app.activeTab, private_mode: app.privateMode, safe_mode: false, sleep_after_secs: app.sleepAfterSecs, search_engine: app.searchEngine });
      return;
    }
    if (msg.type === "new_tab") {
      const id = "tab-" + (Date.now() % 100000);
      app.tabs.push({ id, url: msg.url || "millm://newtab", title: msg.url || "Nueva pestaña", sleeping: false, private: app.privateMode });
      app.activeTab = id;
      renderChrome();
      return;
    }
    if (msg.type === "close_tab") {
      app.tabs = app.tabs.filter((t) => t.id !== msg.tab_id);
      if (!app.tabs.length) app.tabs.push({ id: "tab-1", url: "millm://newtab", title: "Nueva pestaña", sleeping: false, private: app.privateMode });
      if (!app.tabs.some((t) => t.id === app.activeTab)) app.activeTab = app.tabs[0].id;
      renderChrome();
      return;
    }
    if (msg.type === "activate_tab") { app.activeTab = msg.tab_id; renderChrome(); return; }
    if (msg.type === "set_search_engine" && SEARCH_ENGINES[msg.engine]) {
      app.searchEngine = msg.engine;
      renderSearchEngineUi();
      return;
    }
    if (msg.type === "navigate") {
      const info = SEARCH_ENGINES[app.searchEngine] || SEARCH_ENGINES.google;
      const target = msg.url.includes(".") || msg.url.startsWith("http") || msg.url.startsWith("millm://")
        ? msg.url
        : info.url(msg.url);
      app.tabs = app.tabs.map((t) => t.id === app.activeTab ? Object.assign({}, t, { url: target, title: target }) : t);
      renderChrome();
      return;
    }
    if (msg.type === "toggle_private") { app.privateMode = !app.privateMode; renderChrome(); return; }
    if (msg.type === "new_background_tab" && msg.url) {
      const id = "tab-" + (Date.now() % 100000);
      app.tabs.push({ id, url: msg.url, title: msg.url, sleeping: true, lifecycle: "discarded", private: app.privateMode });
      renderChrome();
      return;
    }
    if (msg.type === "toggle_pin_tab") {
      app.tabs = app.tabs.map((t) => t.id === msg.tab_id ? Object.assign({}, t, { pinned: !t.pinned }) : t);
      renderChrome();
      return;
    }
    if (msg.type === "set_max_live_tabs" && typeof msg.limit === "number") {
      app.maxLiveTabs = msg.limit;
      renderChrome();
      return;
    }
    if (msg.type === "trim_memory_now") {
      showToast("Recorte de RAM simulado en modo vista previa.", false);
    }
  }

  // ------------------------------------------------------------ eventos UI

  function submitNavigation(raw) {
    const val = String(raw || "").trim();
    if (!val) return;
    setSettings(false);
    setConsole(false);
    if (app.aiExpanded) setAiDrawer(true, false);
    setLoading(val !== "millm://newtab");
    dispatch({ type: "navigate", url: val });
  }

  $("navForm").addEventListener("submit", (ev) => {
    ev.preventDefault();
    submitNavigation($("omnibox").value);
    $("omnibox").blur();
  });

  $("newTabSearchForm").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const val = $("newTabSearchInput").value.trim();
    if (!val) return;
    $("newTabSearchInput").value = "";
    submitNavigation(val);
  });

  function setSearchEngine(engine) {
    if (!SEARCH_ENGINES[engine]) return;
    app.searchEngine = engine;
    renderSearchEngineUi();
    dispatch({ type: "set_search_engine", engine });
  }

  $("btnEngineCycle").addEventListener("click", () => {
    const idx = ENGINE_ORDER.indexOf(app.searchEngine);
    const next = ENGINE_ORDER[(idx + 1) % ENGINE_ORDER.length];
    setSearchEngine(next);
  });

  document.querySelectorAll(".epill").forEach((btn) => {
    btn.addEventListener("click", () => setSearchEngine(btn.dataset.engine));
  });

  $("searchEngineSelect").addEventListener("change", () => {
    setSearchEngine($("searchEngineSelect").value);
  });

  $("btnBookmark").addEventListener("click", () => {
    const cur = activeTab();
    if (!cur || !cur.url || !cur.url.startsWith("http")) {
      showToast("Abrí primero una página web para guardarla en marcadores.", false);
      return;
    }
    dispatch({ type: "toggle_bookmark", url: cur.url, title: cur.title || cur.url });
  });

  $("btnZoomReset").addEventListener("click", () => dispatch({ type: "zoom_tab", direction: "reset" }));
  $("btnFindToggle").addEventListener("click", () => setFindBar(!app.findOpen));
  $("btnFindClose").addEventListener("click", () => setFindBar(false));
  $("btnFindNext").addEventListener("click", () => {
    dispatch({ type: "find_in_page", query: $("findInput").value, backwards: false });
  });
  $("btnFindPrev").addEventListener("click", () => {
    dispatch({ type: "find_in_page", query: $("findInput").value, backwards: true });
  });
  $("findInput").addEventListener("keydown", (ev) => {
    if (ev.key === "Enter") {
      ev.preventDefault();
      dispatch({ type: "find_in_page", query: $("findInput").value, backwards: ev.shiftKey });
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      setFindBar(false);
    }
  });

  // ---- Multi-IA & Lienzo Vivo ----
  $("btnAiCanvas").addEventListener("click", () => setAiDrawer(!app.aiOpen));
  $("btnStageOpenAi").addEventListener("click", () => setAiDrawer(true, false));
  $("btnStageReopenTab").addEventListener("click", () => dispatch({ type: "reopen_closed_tab" }));
  $("btnAiClose").addEventListener("click", () => setAiDrawer(false));
  $("btnAiExpand").addEventListener("click", () => setAiDrawer(true, !app.aiExpanded));
  $("btnAiClearChat").addEventListener("click", () => {
    app.chatHistory = [];
    renderChatMessages();
  });

  document.querySelectorAll(".ppill").forEach((btn) => {
    btn.addEventListener("click", () => {
      const pid = btn.dataset.qprov;
      app.quickAi.active_provider = pid;
      renderQuickAi();
      dispatch({ type: "quick_ai_set_active", provider: pid });
    });
  });

  $("btnQuickSaveKey").addEventListener("click", () => saveQuickProviderConfig());
  $("quickApiKeyInput").addEventListener("keydown", (ev) => {
    if (ev.key === "Enter") {
      ev.preventDefault();
      saveQuickProviderConfig();
    }
  });
  $("btnQuickClearKey").addEventListener("click", () => {
    const pid = (app.quickAi && app.quickAi.active_provider) || "deepseek";
    dispatch({ type: "quick_ai_clear_key", provider: pid });
  });

  document.querySelectorAll("[data-canvas-preset]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const preset = CANVAS_PRESETS[btn.dataset.canvasPreset];
      if (preset) {
        applyCanvasPatch(preset, { persist: true, recordUndo: true });
        showToast("Tema aplicado al Lienzo", false);
      }
    });
  });
  $("btnCanvasUndo").addEventListener("click", () => undoCanvasChange());
  $("btnCanvasReset").addEventListener("click", () => {
    applyCanvasPatch({ reset: true }, { persist: true, recordUndo: true });
    showToast("Lienzo restaurado al diseño original", false);
  });

  document.querySelectorAll("[data-ai-chip]").forEach((btn) => {
    btn.addEventListener("click", () => sendChatPrompt(btn.dataset.aiChip));
  });

  $("aiChatForm").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const inp = $("aiChatInput");
    const text = inp.value.trim();
    if (!text) return;
    inp.value = "";
    sendChatPrompt(text);
  });

  $("btnBack").addEventListener("click", () => dispatch({ type: "back" }));
  $("btnForward").addEventListener("click", () => dispatch({ type: "forward" }));
  $("btnReload").addEventListener("click", () => {
    setLoading(true);
    dispatch({ type: "reload" });
  });
  $("btnHome").addEventListener("click", () => submitNavigation("millm://newtab"));
  $("btnPrivate").addEventListener("click", () => dispatch({ type: "toggle_private" }));
  $("btnNewTab").addEventListener("click", () => {
    setSettings(false);
    setConsole(false);
    dispatch({ type: "new_tab", url: null });
    setTimeout(() => {
      const inp = $("newTabSearchInput");
      if (inp) inp.focus();
    }, 40);
  });
  $("btnShield").addEventListener("click", () => setConsole(!app.consoleOpen));
  $("btnConsole").addEventListener("click", () => setConsole(!app.consoleOpen));
  $("btnStageConsole").addEventListener("click", () => setConsole(true));
  $("btnCloseConsole").addEventListener("click", () => setConsole(false));
  $("btnClearConsole").addEventListener("click", () => { app.logs = []; renderLogs(); });
  $("btnSettings").addEventListener("click", () => setSettings(!app.settingsOpen));
  $("btnCloseSettings").addEventListener("click", () => setSettings(false));
  $("btnCloseToast").addEventListener("click", () => $("toastBanner").classList.add("hidden"));

  document.querySelectorAll("[data-open-settings]").forEach((btn) => {
    btn.addEventListener("click", () => setSettings(true, btn.dataset.openSettings));
  });
  document.querySelectorAll(".stab").forEach((btn) => {
    btn.addEventListener("click", () => switchSettingsTab(btn.dataset.stab));
  });

  // ---- Rendimiento GPU / Red / Ciclo de vida ----
  $("gpuModeSelect").addEventListener("change", savePerfSettings);
  $("networkModeSelect").addEventListener("change", savePerfSettings);
  $("chkBuiltinShield").addEventListener("change", savePerfSettings);
  if ($("chkYoutubeLite")) $("chkYoutubeLite").addEventListener("change", savePerfSettings);
  if ($("chkYoutubeH264")) $("chkYoutubeH264").addEventListener("change", savePerfSettings);
  if ($("maxLiveTabsSelect")) $("maxLiveTabsSelect").addEventListener("change", savePerfSettings);
  if ($("btnRamMeter")) {
    $("btnRamMeter").addEventListener("click", () => {
      dispatch({ type: "trim_memory_now" });
      showToast("Recortando working set de procesos...", false);
    });
  }

  // ---- Listeners delegados (evitan fugas de memoria en re-renders) ----
  $("tabStrip").addEventListener("click", (ev) => {
    const closeBtn = ev.target.closest("[data-close-tab]");
    if (closeBtn) {
      ev.stopPropagation();
      dispatch({ type: "close_tab", tab_id: closeBtn.dataset.closeTab });
      return;
    }
    const pinBtn = ev.target.closest("[data-pin-tab]");
    if (pinBtn) {
      ev.stopPropagation();
      dispatch({ type: "toggle_pin_tab", tab_id: pinBtn.dataset.pinTab });
      return;
    }
    const tabEl = ev.target.closest(".tab");
    if (tabEl && tabEl.dataset.tabId) {
      setSettings(false);
      setConsole(false);
      dispatch({ type: "activate_tab", tab_id: tabEl.dataset.tabId });
    }
  });
  $("tabStrip").addEventListener("auxclick", (ev) => {
    if (ev.button !== 1) return;
    const tabEl = ev.target.closest(".tab");
    if (tabEl && tabEl.dataset.tabId) {
      ev.preventDefault();
      dispatch({ type: "close_tab", tab_id: tabEl.dataset.tabId });
    }
  });
  $("bookmarksBar").addEventListener("click", (ev) => {
    const rmBtn = ev.target.closest("[data-bm-remove]");
    if (rmBtn) {
      ev.stopPropagation();
      dispatch({ type: "remove_bookmark", url: rmBtn.dataset.bmRemove });
      return;
    }
    const openBtn = ev.target.closest("[data-bm-open]");
    if (openBtn && openBtn.dataset.bmOpen) {
      submitNavigation(openBtn.dataset.bmOpen);
    }
  });
  $("shortcutGrid").addEventListener("click", (ev) => {
    const tile = ev.target.closest("[data-nav-url]");
    if (tile && tile.dataset.navUrl) {
      submitNavigation(tile.dataset.navUrl);
    }
  });
  $("historyList").addEventListener("click", (ev) => {
    const btn = ev.target.closest("[data-history-url]");
    if (btn && btn.dataset.historyUrl) {
      setSettings(false);
      dispatch({ type: "new_tab", url: btn.dataset.historyUrl });
    }
  });

  // ---- Módulos e IA ----
  $("btnPromptGuide").addEventListener("click", () => {
    setMsg("moduleMsg", "Copiando Prompt Guía...", false);
    dispatch({ type: "get_prompt_guide" });
  });
  $("aiProfileSelect").addEventListener("change", () => {
    const preset = LOCAL_AI_PRESETS[$("aiProfileSelect").value];
    if (preset) $("aiLocalModel").value = preset.model;
  });
  $("btnAiGenerate").addEventListener("click", () => {
    const prompt = $("aiPromptInput").value.trim();
    if (!prompt) { setMsg("aiMsg", "Describí primero qué función querés generar.", true); return; }
    const sel = $("aiProfileSelect").value;
    setMsg("aiMsg", "Consultando IA...", false);
    if (sel.startsWith("vault:")) {
      dispatch({ type: "ai_generate_module", profile_id: sel.slice(6), prompt });
    } else if (sel.startsWith("quick:")) {
      dispatch({ type: "ai_generate_module", quick_provider: sel.slice(6), prompt });
    } else {
      const local = LOCAL_AI_PRESETS[sel] || LOCAL_AI_PRESETS.__local_millm__;
      const model = $("aiLocalModel").value.trim() || local.model;
      dispatch({ type: "ai_generate_module", endpoint: local.endpoint, model, prompt });
    }
  });
  $("btnInstallModule").addEventListener("click", () => {
    const raw = $("moduleJson").value.trim();
    if (!raw) { setMsg("moduleMsg", "Pegá primero el JSON del módulo.", true); return; }
    setMsg("moduleMsg", "Validando...", false);
    dispatch({ type: "install_module", manifest_json: raw });
  });
  $("moduleList").addEventListener("click", (ev) => {
    const btn = ev.target.closest("[data-module-action]");
    if (!btn) return;
    const id = btn.dataset.moduleId;
    const action = btn.dataset.moduleAction;
    if (action === "promote") dispatch({ type: "promote_module", module_id: id });
    else if (action === "enable") dispatch({ type: "set_module_enabled", module_id: id, enabled: true });
    else if (action === "disable") dispatch({ type: "set_module_enabled", module_id: id, enabled: false });
    else if (action === "rollback" && window.confirm("¿Revertir el módulo «" + id + "»?")) {
      dispatch({ type: "rollback_module", module_id: id });
    } else if (action === "remove" && window.confirm("¿Quitar el módulo «" + id + "»?")) {
      dispatch({ type: "remove_module", module_id: id });
    }
  });

  // ---- WASM Sandbox ----
  $("btnWasmSampleOk").addEventListener("click", () => {
    $("wasmId").value = "demo-wat-ok";
    $("wasmIsBase64").checked = false;
    $("wasmSource").value = SAMPLE_WAT_OK;
  });
  $("btnWasmSampleLoop").addEventListener("click", () => {
    $("wasmId").value = "test-watchdog-loop";
    $("wasmIsBase64").checked = false;
    $("wasmSource").value = SAMPLE_WAT_INFINITE;
  });
  $("btnWasmRegister").addEventListener("click", () => {
    const id = $("wasmId").value.trim();
    const source = $("wasmSource").value.trim();
    if (!id || !source) { setMsg("wasmMsg", "Completá el ID y el código WAT/WASM.", true); return; }
    dispatch({ type: "wasm_register", module_id: id, source, is_base64: $("wasmIsBase64").checked });
  });

  // ---- Bóveda ----
  $("btnVaultUnlock").addEventListener("click", () => {
    const pass = $("vaultPassphrase").value;
    $("vaultPassphrase").value = "";
    dispatch({ type: "vault_unlock", passphrase: pass });
  });
  $("btnVaultLock").addEventListener("click", () => dispatch({ type: "vault_lock" }));
  document.querySelectorAll("[data-vault-preset]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const p = VAULT_PRESETS[btn.dataset.vaultPreset];
      if (!p) return;
      $("vpId").value = p.id;
      $("vpProvider").value = p.provider;
      $("vpEndpoint").value = p.endpoint;
      $("vpModel").value = p.model;
    });
  });
  $("btnVaultSave").addEventListener("click", () => {
    const keyVal = $("vpApiKey").value;
    $("vpApiKey").value = "";
    dispatch({
      type: "vault_save_profile",
      id: $("vpId").value.trim(),
      provider: $("vpProvider").value.trim(),
      endpoint: $("vpEndpoint").value.trim(),
      model: $("vpModel").value.trim(),
      api_key: keyVal.trim() ? keyVal.trim() : null
    });
  });

  // ---- Backup y Migración (Fase 2.1) ----
  if ($("btnDetectBrowsers")) {
    $("btnDetectBrowsers").addEventListener("click", () => {
      setMsg("migrationMsg", "Buscando perfiles instalados...", false);
      dispatch({ type: "detect_browsers" });
    });
  }
  if ($("detectedBrowsersList")) {
    $("detectedBrowsersList").addEventListener("click", (ev) => {
      const btn = ev.target.closest("[data-import-browser]");
      if (!btn) return;
      setMsg("migrationMsg", "Importando datos locales...", false);
      dispatch({
        type: "import_from_browser",
        browser_id: btn.dataset.importBrowser,
        bookmarks: Boolean(!$("chkMigBookmarks") || $("chkMigBookmarks").checked),
        history: Boolean(!$("chkMigHistory") || $("chkMigHistory").checked),
        cookies: Boolean($("chkMigCookies") && $("chkMigCookies").checked)
      });
    });
  }
  if ($("btnPickCookiesImport")) {
    $("btnPickCookiesImport").addEventListener("click", () => {
      dispatch({ type: "pick_file", target_id: "cookiesImportPath", mode: "open", title: "Elegir archivo de cookies", filters: [["Cookies", ["txt", "json", "enc"]]] });
    });
  }
  if ($("btnPickCookiesExport")) {
    $("btnPickCookiesExport").addEventListener("click", () => {
      dispatch({ type: "pick_file", target_id: "cookiesExportPath", mode: "save", title: "Guardar cookies cifradas", default_name: "millm-cookies.millm-cookies.enc", filters: [["Cookies cifradas", ["enc"]]] });
    });
  }
  if ($("btnPickBackupExport")) {
    $("btnPickBackupExport").addEventListener("click", () => {
      dispatch({ type: "pick_file", target_id: "backupExportPath", mode: "save", title: "Guardar respaldo cifrado", default_name: "millm-backup.millm-backup.enc", filters: [["Respaldo MiLLM", ["enc"]]] });
    });
  }
  if ($("btnPickBackupImport")) {
    $("btnPickBackupImport").addEventListener("click", () => {
      dispatch({ type: "pick_file", target_id: "backupImportPath", mode: "open", title: "Elegir respaldo cifrado", filters: [["Respaldo MiLLM", ["enc"]]] });
    });
  }
  if ($("btnCookiesImport")) {
    $("btnCookiesImport").addEventListener("click", () => {
      const path = ($("cookiesImportPath") && $("cookiesImportPath").value.trim()) || "";
      const pass = ($("cookiesImportPass") && $("cookiesImportPass").value) || "";
      if ($("cookiesImportPass")) $("cookiesImportPass").value = "";
      if (!path) { setMsg("migrationMsg", "Indicá la ruta del archivo de cookies.", true); return; }
      setMsg("migrationMsg", "Importando cookies...", false);
      dispatch({ type: "import_cookies_file", path, passphrase: pass || null });
    });
  }
  if ($("btnCookiesExport")) {
    $("btnCookiesExport").addEventListener("click", () => {
      const path = ($("cookiesExportPath") && $("cookiesExportPath").value.trim()) || "";
      const pass = ($("cookiesExportPass") && $("cookiesExportPass").value) || "";
      if ($("cookiesExportPass")) $("cookiesExportPass").value = "";
      setMsg("migrationMsg", "Exportando cookies cifradas...", false);
      dispatch({ type: "export_cookies_encrypted", path, passphrase: pass });
    });
  }
  $("btnBackupExport").addEventListener("click", () => {
    const pass = $("backupExportPass").value;
    $("backupExportPass").value = "";
    const includeCookies = Boolean($("chkBackupIncludeCookies") && $("chkBackupIncludeCookies").checked);
    setMsg("backupMsg", "Exportando...", false);
    dispatch({ type: "backup_export", path: $("backupExportPath").value.trim(), passphrase: pass, include_cookies: includeCookies });
  });
  $("btnBackupImport").addEventListener("click", () => {
    const path = $("backupImportPath").value.trim();
    const pass = $("backupImportPass").value;
    $("backupImportPass").value = "";
    if (!path) { setMsg("backupMsg", "Indicá la ruta del respaldo.", true); return; }
    if (!window.confirm("¿Restaurar el perfil desde este respaldo cifrado?")) return;
    dispatch({ type: "backup_import", path, passphrase: pass });
  });

  // ---- Privacidad y Feedback ----
  $("sleepTimeoutSelect").addEventListener("change", () => {
    dispatch({ type: "set_sleep_timeout", seconds: Number($("sleepTimeoutSelect").value) || 120 });
  });
  $("btnRefreshHistory").addEventListener("click", () => dispatch({ type: "get_history" }));
  $("btnRefreshDownloads").addEventListener("click", () => dispatch({ type: "list_downloads" }));
  $("btnClearHistory").addEventListener("click", () => {
    if (window.confirm("¿Borrar todo el historial local?")) dispatch({ type: "clear_history" });
  });
  $("chkTelemetry").addEventListener("change", () => {
    dispatch({ type: "telemetry_set", enabled: $("chkTelemetry").checked });
  });
  $("btnOpenCrashReport").addEventListener("click", () => {
    setSettings(false);
    dispatch({ type: "open_crash_report" });
  });
  $("btnSuggestOpen").addEventListener("click", () => {
    setSettings(false);
    dispatch({ type: "suggest_feature", title: $("fbTitle").value.trim(), description: $("fbDesc").value.trim(), open_tab: true });
  });
  $("btnSuggestCopy").addEventListener("click", () => {
    dispatch({ type: "suggest_feature", title: $("fbTitle").value.trim(), description: $("fbDesc").value.trim(), open_tab: false });
  });

  // ---- Atajos de teclado ----
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "F5") {
      ev.preventDefault();
      setLoading(true);
      dispatch({ type: "reload" });
      return;
    }
    if (ev.altKey && !ev.ctrlKey && !ev.metaKey) {
      if (ev.key === "ArrowLeft") { ev.preventDefault(); dispatch({ type: "back" }); return; }
      if (ev.key === "ArrowRight") { ev.preventDefault(); dispatch({ type: "forward" }); return; }
    }
    if (ev.key === "Escape") {
      if (app.findOpen) { setFindBar(false); return; }
      if (app.aiExpanded) { setAiDrawer(true, false); return; }
      if (app.settingsOpen) { setSettings(false); return; }
      if (app.consoleOpen) { setConsole(false); return; }
    }
    const ctrl = ev.ctrlKey || ev.metaKey;
    if (!ctrl) return;
    const key = ev.key.toLowerCase();

    if (ev.shiftKey && key === "t") {
      ev.preventDefault();
      dispatch({ type: "reopen_closed_tab" });
      return;
    }
    if (ev.shiftKey && key === "a") {
      ev.preventDefault();
      setAiDrawer(!app.aiOpen);
      return;
    }
    if (ev.shiftKey && key === "b") {
      ev.preventDefault();
      app.bookmarksBarManual = app.bookmarksBarManual === null ? false : !app.bookmarksBarManual;
      renderBookmarks();
      return;
    }

    if (key === "l" || key === "k") {
      ev.preventDefault();
      setSettings(false);
      setConsole(false);
      $("omnibox").focus();
      $("omnibox").select();
    } else if (key === "t") {
      ev.preventDefault();
      setSettings(false);
      setConsole(false);
      dispatch({ type: "new_tab", url: null });
    } else if (key === "w") {
      ev.preventDefault();
      if (app.activeTab) dispatch({ type: "close_tab", tab_id: app.activeTab });
    } else if (key === "r") {
      ev.preventDefault();
      setLoading(true);
      dispatch({ type: "reload" });
    } else if (key === "d") {
      ev.preventDefault();
      $("btnBookmark").click();
    } else if (key === "f") {
      ev.preventDefault();
      setFindBar(true);
    } else if (key === "=" || key === "+") {
      ev.preventDefault();
      dispatch({ type: "zoom_tab", direction: "in" });
    } else if (key === "-") {
      ev.preventDefault();
      dispatch({ type: "zoom_tab", direction: "out" });
    } else if (key === "0") {
      ev.preventDefault();
      dispatch({ type: "zoom_tab", direction: "reset" });
    } else if (key === "`") {
      ev.preventDefault();
      setConsole(!app.consoleOpen);
    }
  });

  if (typeof ResizeObserver === "function") {
    const ro = new ResizeObserver(() => syncLayout());
    ro.observe($("chromeTop"));
  }
  window.addEventListener("resize", syncLayout);

  window.MiLLM = {
    version: "1.0",
    log(message) { dispatch({ type: "log", message: String(message == null ? "" : message) }); },
    navigate(url) { submitNavigation(url); },
    newTab(url) { dispatch({ type: "new_tab", url: url ? String(url) : null }); }
  };

  renderShortcuts();
  renderSearchEngineUi();
  renderWidgets();
  renderModules();
  renderVault();
  renderQuickAi();
  renderWasm();
  dispatch({ type: "get_state" });
  dispatch({ type: "get_proxy_info" });
  dispatch({ type: "get_perf_settings" });
  dispatch({ type: "list_bookmarks" });
  dispatch({ type: "quick_ai_get" });
  dispatch({ type: "canvas_get" });
  dispatch({ type: "list_modules" });
  syncLayout();
})();
