// MiLLM Browser — Chrome UI (v1.1.0).
// Comunica con el núcleo Rust por IPC nativo de wry: window.ipc.postMessage(JSON).
// Rust responde invocando window.__millmRecv(evento).
(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const HAS_IPC = Boolean(window.ipc && typeof window.ipc.postMessage === "function");

  const SEARCH_ENGINES = {
    google: { label: "Google", short: "G", url: (q) => "https://www.google.com/search?q=" + encodeURIComponent(q) },
    duckduckgo: { label: "DuckDuckGo", short: "DDG", url: (q) => "https://duckduckgo.com/?q=" + encodeURIComponent(q) },
    youtube: { label: "YouTube", short: "YT", url: (q) => "https://www.youtube.com/results?search_query=" + encodeURIComponent(q) },
    bing: { label: "Bing", short: "B", url: (q) => "https://www.bing.com/search?q=" + encodeURIComponent(q) }
  };
  const ENGINE_ORDER = ["google", "duckduckgo", "youtube", "bing"];

  const LOCAL_AI_PRESETS = {
    __local_millm__: { endpoint: "http://127.0.0.1:7860/v1/chat/completions", model: "millm-local" },
    __local_ollama__: { endpoint: "http://127.0.0.1:11434/v1/chat/completions", model: "qwen2.5-coder:7b" },
    __local_llama__: { endpoint: "http://127.0.0.1:8080/v1/chat/completions", model: "local-model" }
  };

  const VAULT_PRESETS = {
    "millm-studio": { id: "millm-studio", provider: "millm-studio", endpoint: "http://127.0.0.1:7860/v1/chat/completions", model: "millm-local" },
    ollama: { id: "ollama-local", provider: "ollama", endpoint: "http://127.0.0.1:11434/v1/chat/completions", model: "qwen2.5-coder:7b" },
    openai: { id: "openai-main", provider: "openai", endpoint: "https://api.openai.com/v1/chat/completions", model: "gpt-4o-mini" },
    gemini: { id: "gemini-main", provider: "gemini", endpoint: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", model: "gemini-2.5-flash" },
    deepseek: { id: "deepseek-main", provider: "deepseek", endpoint: "https://api.deepseek.com/v1/chat/completions", model: "deepseek-chat" },
    openrouter: { id: "openrouter-main", provider: "openrouter", endpoint: "https://openrouter.ai/api/v1/chat/completions", model: "openrouter/auto" }
  };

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
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", (attrs && attrs.sw) || "1.8");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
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

  const app = {
    tabs: [],
    activeTab: null,
    privateMode: false,
    safeMode: false,
    sleepAfterSecs: 300,
    searchEngine: "google",
    logs: [],
    modules: [],
    widgets: [],
    wasmModules: [],
    vault: { exists: false, unlocked: false, entries: [] },
    telemetry: null,
    history: [],
    settingsOpen: false,
    consoleOpen: false,
    activeSettingsTab: "modules",
    loading: false
  };

  let toastTimer = null;
  let loadTimer = null;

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
    toastTimer = setTimeout(() => el.classList.add("hidden"), isError ? 6000 : 3200);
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

  // --------------------------------------------------- layout Multi-WebView

  function syncLayout() {
    const topEl = $("chromeTop");
    const top = Math.ceil(topEl ? topEl.getBoundingClientRect().height : 84);
    send({
      type: "set_layout",
      top,
      bottom: 0,
      content_visible: !app.settingsOpen && !app.consoleOpen
    });
  }

  // ------------------------------------------------------------------ render

  function activeTab() {
    return app.tabs.find((t) => t.id === app.activeTab) || null;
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

  function setStatus(text, isError) {
    if (text && isError) showToast(text, true);
  }

  function renderSearchEngineUi() {
    const info = SEARCH_ENGINES[app.searchEngine] || SEARCH_ENGINES.google;
    const cycleBtn = $("btnEngineCycle");
    if (cycleBtn) {
      cycleBtn.textContent = info.short;
      cycleBtn.title = "Buscador: " + info.label + " (clic para cambiar)";
    }
    const omni = $("omnibox");
    if (omni) {
      omni.placeholder = "Buscar en " + info.label + " o escribir una URL (Ctrl+L)";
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

  function renderTabs() {
    const strip = $("tabStrip");
    const newTabBtn = $("btnNewTab");
    strip.textContent = "";
    app.tabs.forEach((tab) => {
      const el = document.createElement("div");
      el.className = "tab" +
        (tab.id === app.activeTab ? " active" : "") +
        (tab.sleeping ? " sleeping" : "") +
        (tab.private ? " private" : "");
      el.setAttribute("role", "tab");
      el.setAttribute("aria-selected", tab.id === app.activeTab ? "true" : "false");
      el.title = (tab.title || tab.url || "Nueva pestaña") + (tab.sleeping ? " (dormida)" : "");

      const dot = document.createElement("span");
      dot.className = "tab-dot";
      el.appendChild(dot);

      if (tab.sleeping) {
        const z = document.createElement("span");
        z.className = "tab-sleep";
        z.textContent = "z";
        el.appendChild(z);
      }

      const label = document.createElement("span");
      label.className = "tab-title";
      const displayTitle = tab.title && tab.title !== "Nueva pestaña"
        ? tab.title
        : (tab.url && tab.url !== "millm://newtab" ? tab.url.replace(/^https?:\/\//, "") : "Nueva pestaña");
      label.textContent = displayTitle;

      const close = document.createElement("button");
      close.type = "button";
      close.className = "tab-close";
      close.setAttribute("aria-label", "Cerrar pestaña");
      close.title = app.tabs.length <= 1 ? "Cerrar navegador" : "Cerrar pestaña (Ctrl+W)";
      close.appendChild(makeSvg("0 0 12 12", 11, 11, ["M3 3l6 6M9 3l-6 6"], { sw: "1.7" }));
      close.addEventListener("click", (ev) => {
        ev.stopPropagation();
        dispatch({ type: "close_tab", tab_id: tab.id });
      });

      el.addEventListener("click", () => {
        setSettings(false);
        setConsole(false);
        dispatch({ type: "activate_tab", tab_id: tab.id });
      });
      el.appendChild(label);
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

    $("privatePill").classList.toggle("hidden", !app.privateMode);
    const privBtn = $("btnPrivate");
    privBtn.classList.toggle("active", app.privateMode);
    privBtn.setAttribute("aria-pressed", app.privateMode ? "true" : "false");

    const sleepSelect = $("sleepTimeoutSelect");
    if (sleepSelect && String(app.sleepAfterSecs) !== sleepSelect.value) {
      const opt = Array.from(sleepSelect.options).find((o) => Number(o.value) === app.sleepAfterSecs);
      if (opt) sleepSelect.value = opt.value;
    }

    renderSearchEngineUi();
    renderTabs();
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
    if (app.logs.length > 500) app.logs.shift();
    if (app.consoleOpen) renderLogs();
  }

  function setConsole(open) {
    app.consoleOpen = Boolean(open);
    $("consolePanel").classList.toggle("hidden", !app.consoleOpen);
    if (app.consoleOpen) {
      app.settingsOpen = false;
      $("settingsPanel").classList.add("hidden");
      renderLogs();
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
      btn.textContent = (w.icon ? w.icon + " " : "") + (w.label || "Botón");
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

  // --------------------------------------------------------------- clipboard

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
    } else if (tabName === "wasm") {
      dispatch({ type: "wasm_list" });
    } else if (tabName === "vault") {
      dispatch({ type: "vault_status" });
    } else if (tabName === "privacy") {
      dispatch({ type: "telemetry_get" });
      dispatch({ type: "get_history" });
    }
  }

  function setSettings(open, targetTab) {
    app.settingsOpen = Boolean(open);
    $("settingsPanel").classList.toggle("hidden", !app.settingsOpen);
    if (app.settingsOpen) {
      app.consoleOpen = false;
      $("consolePanel").classList.add("hidden");
      switchSettingsTab(targetTab || app.activeSettingsTab);
    }
    syncLayout();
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

    const sel = $("aiProfileSelect");
    const prev = sel.value;
    sel.textContent = "";
    const addOpt = (val, label) => {
      const o = document.createElement("option");
      o.value = val;
      o.textContent = label;
      sel.appendChild(o);
    };
    if (app.vault.unlocked) {
      app.vault.entries.forEach((e) => {
        addOpt("vault:" + e.id, "Bóveda · " + e.id + " (" + e.provider + " · " + e.model + ")");
      });
    }
    addOpt("__local_millm__", "Local: MiLLM Studio (127.0.0.1:7860)");
    addOpt("__local_ollama__", "Local: Ollama (127.0.0.1:11434)");
    addOpt("__local_llama__", "Local: llama.cpp (127.0.0.1:8080)");
    if (Array.from(sel.options).some((o) => o.value === prev)) sel.value = prev;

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
      useBtn.textContent = "Usar en IA";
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
      btn.addEventListener("click", () => {
        setSettings(false);
        dispatch({ type: "new_tab", url: item.url });
      });
      const ts = document.createElement("span");
      ts.className = "muted small";
      ts.textContent = fmtTime(item.visited_at);
      row.appendChild(btn);
      row.appendChild(ts);
      box.appendChild(row);
    });
  }

  // ----------------------------------------------------- eventos del núcleo

  function snapshot(ev) {
    app.tabs = Array.isArray(ev.tabs) ? ev.tabs : [];
    app.activeTab = ev.active_tab || (app.tabs[0] ? app.tabs[0].id : null);
    app.privateMode = Boolean(ev.private_mode);
    app.safeMode = Boolean(ev.safe_mode);
    if (typeof ev.sleep_after_secs === "number") app.sleepAfterSecs = ev.sleep_after_secs;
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
          t.id === ev.tab_id ? Object.assign({}, t, { url: ev.url, sleeping: false }) : t
        );
        setLoading(ev.url && ev.url !== "millm://newtab");
        renderChrome();
        break;
      case "proxy_info": {
        const countEl = $("shieldCount");
        if (countEl) countEl.textContent = String(ev.rules || 0);
        const btn = $("btnShield");
        if (btn) {
          btn.title = ev.address === "desactivado"
            ? "Proxy local desactivado"
            : "Proxy local " + ev.address + " · reglas activas: " + ev.rules;
        }
        break;
      }
      case "history_list":
        app.history = Array.isArray(ev.items) ? ev.items : [];
        renderHistory();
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
        pushLog({ ts_unix: nowSec(), level: "error", message: ev.message });
        showToast("Error: " + ev.message, true);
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
    if (msg.type === "toggle_private") { app.privateMode = !app.privateMode; renderChrome(); }
  }

  // ------------------------------------------------------------ eventos UI

  function submitNavigation(raw) {
    const val = String(raw || "").trim();
    if (!val) return;
    setSettings(false);
    setConsole(false);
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

  document.querySelectorAll("[data-quick-url]").forEach((btn) => {
    btn.addEventListener("click", () => submitNavigation(btn.dataset.quickUrl));
  });
  document.querySelectorAll("[data-open-settings]").forEach((btn) => {
    btn.addEventListener("click", () => setSettings(true, btn.dataset.openSettings));
  });
  document.querySelectorAll(".stab").forEach((btn) => {
    btn.addEventListener("click", () => switchSettingsTab(btn.dataset.stab));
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

  // ---- Backup ----
  $("btnBackupExport").addEventListener("click", () => {
    const pass = $("backupExportPass").value;
    $("backupExportPass").value = "";
    setMsg("backupMsg", "Exportando...", false);
    dispatch({ type: "backup_export", path: $("backupExportPath").value.trim(), passphrase: pass });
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
    dispatch({ type: "set_sleep_timeout", seconds: Number($("sleepTimeoutSelect").value) || 300 });
  });
  $("btnRefreshHistory").addEventListener("click", () => dispatch({ type: "get_history" }));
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
    if (ev.key === "Escape") {
      if (app.settingsOpen) { setSettings(false); return; }
      if (app.consoleOpen) { setConsole(false); return; }
    }
    const ctrl = ev.ctrlKey || ev.metaKey;
    if (!ctrl) return;
    const key = ev.key.toLowerCase();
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

  renderSearchEngineUi();
  renderWidgets();
  renderModules();
  renderVault();
  renderWasm();
  dispatch({ type: "get_state" });
  dispatch({ type: "get_proxy_info" });
  dispatch({ type: "list_modules" });
  syncLayout();
})();
