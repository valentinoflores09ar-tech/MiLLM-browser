// MiLLM Browser — Chrome UI (Fases 1–5).
// Comunica con el núcleo Rust por IPC nativo de wry: window.ipc.postMessage(JSON).
// Rust responde invocando window.__millmRecv(evento).
// Si se abre chrome.html suelto en un navegador común (sin window.ipc), corre en modo demo.
(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const HAS_IPC = Boolean(window.ipc && typeof window.ipc.postMessage === "function");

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

  const app = {
    tabs: [],
    activeTab: null,
    privateMode: false,
    safeMode: false,
    sleepAfterSecs: 300,
    logs: [],
    modules: [],
    widgets: [],
    wasmModules: [],
    vault: { exists: false, unlocked: false, entries: [] },
    telemetry: null,
    history: [],
    settingsOpen: false,
    consoleOpen: false,
    activeSettingsTab: "modules"
  };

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

  // --------------------------------------------------- layout Multi-WebView

  function syncLayout() {
    const chromeRect = $("chromeBar").getBoundingClientRect();
    const tabsRect = $("tabStrip").getBoundingClientRect();
    const statusRect = $("statusBar").getBoundingClientRect();
    const consoleEl = $("consolePanel");
    const consoleHeight = consoleEl.classList.contains("hidden")
      ? 0
      : consoleEl.getBoundingClientRect().height;
    const top = Math.ceil(chromeRect.height + tabsRect.height);
    const bottom = Math.ceil(statusRect.height + consoleHeight);
    send({
      type: "set_layout",
      top,
      bottom,
      content_visible: !app.settingsOpen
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
    const el = $("statusText");
    el.textContent = text || "";
    el.classList.toggle("error", Boolean(isError));
  }

  function renderTabs() {
    const strip = $("tabStrip");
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

      if (tab.private) {
        const p = document.createElement("span");
        p.className = "tab-priv";
        p.textContent = "🕶";
        el.appendChild(p);
      }
      if (tab.sleeping) {
        const z = document.createElement("span");
        z.className = "tab-sleep";
        z.textContent = "z";
        el.appendChild(z);
      }
      const label = document.createElement("span");
      label.className = "tab-title";
      label.textContent = tab.title || tab.url || "Nueva pestaña";
      const close = document.createElement("button");
      close.type = "button";
      close.className = "tab-close";
      close.setAttribute("aria-label", "Cerrar pestaña");
      close.textContent = "✕";
      close.addEventListener("click", (ev) => {
        ev.stopPropagation();
        dispatch({ type: "close_tab", tab_id: tab.id });
      });
      el.addEventListener("click", () => dispatch({ type: "activate_tab", tab_id: tab.id }));
      el.appendChild(label);
      el.appendChild(close);
      strip.appendChild(el);
    });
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
      omniIcon.textContent = tab && tab.url.startsWith("https://") ? "🔒" : "⌂";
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

    const info = $("stageInfo");
    if (info) {
      if (!tab) {
        info.textContent = "";
      } else {
        const st = tab.sleeping ? "dormida (Tab Sleeping)" : "activa";
        info.textContent = "Pestaña " + tab.id + " · " + st +
          (tab.private ? " · privada (incógnito)" : "") +
          (app.safeMode ? " · MODO SEGURO" : "");
      }
    }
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
    if (app.consoleOpen) renderLogs();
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
      dispatch({ type: "new_tab", url: action.url });
    } else if (action.type === "message") {
      const text = String(action.text || "");
      setStatus(text);
      pushLog({ ts_unix: nowSec(), level: "info", message: text });
    } else if (action.type === "open_panel") {
      const title = String(action.title || "Módulo");
      const text = String(action.text || "");
      pushLog({ ts_unix: nowSec(), level: "info", message: title + ": " + text });
      setConsole(true);
      setStatus(title);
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
      switchSettingsTab(targetTab || app.activeSettingsTab);
    }
    syncLayout();
  }

  // ---- Módulos ----

  function moduleCard(m) {
    const card = document.createElement("article");
    card.className = "module-card";

    const head = document.createElement("div");
    head.className = "module-head";
    const name = document.createElement("strong");
    name.textContent = m.name || m.id;
    const state = document.createElement("span");
    state.className = "module-state " + (m.status === "trusted" ? "state-trusted" : "state-trial");
    state.textContent = m.status === "trusted" ? "Trusted" : "Trial (cuarentena)";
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

    const info = document.createElement("p");
    info.className = "muted module-info";
    const bits = [];
    if (m.rules_count) bits.push("net_rules: " + m.rules_count);
    if (m.has_dom_script) bits.push("dom_script: " + (m.dom_matches || []).join(", "));
    if (m.widgets_count) bits.push("widgets: " + m.widgets_count);
    info.textContent = bits.join(" · ") || "Sin reglas, scripts ni widgets.";
    card.appendChild(info);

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
    if (m.status !== "trusted") addBtn("Confirmar permisos y activar (Trusted)", "promote", "primary-mini");
    else if (m.enabled) addBtn("Desactivar", "disable");
    else addBtn("Activar", "enable");
    addBtn("Revertir versión", "rollback");
    addBtn("Quitar", "remove", "danger-mini");
    card.appendChild(actions);
    return card;
  }

  function renderModules() {
    const box = $("moduleList");
    box.textContent = "";
    if (!HAS_IPC) {
      const p = document.createElement("p");
      p.className = "muted";
      p.textContent = "Modo demo: ejecutá la app nativa para instalar y gestionar módulos.";
      box.appendChild(p);
      return;
    }
    if (!app.modules.length) {
      const p = document.createElement("p");
      p.className = "muted";
      p.textContent = "Todavía no hay módulos instalados. Generá uno con IA arriba o pegá un millm_module.json.";
      box.appendChild(p);
      return;
    }
    app.modules.forEach((m) => box.appendChild(moduleCard(m)));
  }

  // ---- Bóveda ----

  function renderVault() {
    const badge = $("vaultBadge");
    badge.className = "module-state " + (app.vault.unlocked ? "state-trusted" : "state-trial");
    badge.textContent = app.vault.unlocked
      ? "Desbloqueada (" + app.vault.entries.length + " perfiles)"
      : (app.vault.exists ? "Bloqueada" : "Sin crear");
    $("vaultEditor").classList.toggle("hidden", !app.vault.unlocked);

    // Actualizar selector de perfiles en Generador IA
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
    addOpt("__local_millm__", "Local directo: MiLLM Studio (127.0.0.1:7860)");
    addOpt("__local_ollama__", "Local directo: Ollama (127.0.0.1:11434)");
    addOpt("__local_llama__", "Local directo: llama.cpp (127.0.0.1:8080)");
    if (Array.from(sel.options).some((o) => o.value === prev)) sel.value = prev;

    const list = $("vaultList");
    list.textContent = "";
    if (!app.vault.unlocked) return;
    if (!app.vault.entries.length) {
      const p = document.createElement("p");
      p.className = "muted";
      p.textContent = "Bóveda desbloqueada sin perfiles guardados todavía.";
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
      key.textContent = e.has_key ? "Key: " + e.key_hint : "Sin API key (local)";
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
      useBtn.textContent = "Usar en Generador IA";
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

  // ---- WASM Sandbox ----

  function renderWasm() {
    const box = $("wasmList");
    box.textContent = "";
    if (!app.wasmModules.length) {
      const p = document.createElement("p");
      p.className = "muted";
      p.textContent = "Todavía no hay módulos WASM registrados. Cargá un ejemplo arriba para probar el Watchdog.";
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
      badge.textContent = m.trust === "trusted" ? "Trusted WASM" : "Trial Sandbox";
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
        if (r.verdict === "passed") {
          rep.textContent = "Última ejecución OK · ret=" + r.return_code +
            " · fuel=" + r.fuel_consumed + "/" + r.fuel_limit +
            " · " + r.elapsed_ms + " ms";
        } else {
          rep.textContent = "WATCHDOG DETUVO EL MÓDULO: " + (r.kill_summary || "error") +
            " · fuel=" + r.fuel_consumed + "/" + r.fuel_limit +
            " · " + r.elapsed_ms + " ms";
        }
        card.appendChild(rep);
      }

      const acts = document.createElement("div");
      acts.className = "module-actions";
      const runBtn = document.createElement("button");
      runBtn.type = "button";
      runBtn.className = "btn-mini primary-mini";
      runBtn.textContent = "Ejecutar en Sandbox";
      runBtn.addEventListener("click", () => {
        setMsg("wasmMsg", "Ejecutando «" + m.id + "» supervisado por Watchdog...", false);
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

  // ---- Telemetría e Historial ----

  function renderTelemetry() {
    const t = app.telemetry;
    if (!t) return;
    $("chkTelemetry").checked = Boolean(t.enabled);
    const badge = $("telemetryBadge");
    badge.className = "module-state " + (t.enabled ? "state-trusted" : "state-trial");
    badge.textContent = t.enabled ? "Activada (opt-in)" : "Desactivada";
    $("telemetryPreview").textContent = JSON.stringify(t.preview_report, null, 2);
  }

  function renderHistory() {
    const box = $("historyList");
    box.textContent = "";
    if (!app.history.length) {
      const p = document.createElement("p");
      p.className = "muted small";
      p.textContent = "Sin entradas recientes en el historial.";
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
        renderChrome();
        setStatus("Cargando " + ev.url);
        break;
      case "shell_action":
        setStatus("Acción: " + ev.action);
        break;
      case "pong":
        setStatus("Pong · núcleo " + ev.version);
        break;
      case "proxy_info":
        setStatus(
          ev.address === "desactivado"
            ? "Proxy local desactivado"
            : "Proxy local " + ev.address + " · net_rules: " + ev.rules
        );
        break;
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
        setMsg("moduleMsg", "Prompt Guía copiado al portapapeles. Pegalo en cualquier IA y traé el JSON de vuelta.", false);
        setStatus("Prompt Guía copiado");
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
            ? "OK «" + r.module_id + "»: ret=" + r.return_code + " · fuel=" + r.fuel_consumed + " · " + r.elapsed_ms + " ms"
            : "Watchdog mató «" + r.module_id + "»: " + (r.kill_summary || "límite excedido");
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
          setMsg("fbMsg", "Plantilla lista (copiada al portapapeles).", false);
        }
        break;
      case "error":
        pushLog({ ts_unix: nowSec(), level: "error", message: ev.message });
        setStatus("Error: " + ev.message, true);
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
      snapshot({ tabs: app.tabs, active_tab: app.activeTab, private_mode: app.privateMode, safe_mode: false, sleep_after_secs: app.sleepAfterSecs });
      return;
    }
    if (msg.type === "new_tab") {
      const id = "tab-" + (app.tabs.length + 1);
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
    if (msg.type === "activate_tab") {
      app.activeTab = msg.tab_id;
      renderChrome();
      return;
    }
    if (msg.type === "navigate") {
      app.tabs = app.tabs.map((t) => t.id === app.activeTab ? Object.assign({}, t, { url: msg.url, title: msg.url, sleeping: false }) : t);
      renderChrome();
      return;
    }
    if (msg.type === "toggle_private") {
      app.privateMode = !app.privateMode;
      renderChrome();
      return;
    }
    if (msg.type === "set_sleep_timeout") {
      app.sleepAfterSecs = msg.seconds;
      renderChrome();
      return;
    }
    setStatus("Modo demo: ejecutá el binario nativo para " + msg.type);
  }

  // ------------------------------------------------------------ eventos UI

  $("navForm").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const raw = $("omnibox").value.trim();
    if (!raw) return;
    setSettings(false);
    dispatch({ type: "navigate", url: raw });
    $("omnibox").blur();
  });

  $("btnBack").addEventListener("click", () => dispatch({ type: "back" }));
  $("btnForward").addEventListener("click", () => dispatch({ type: "forward" }));
  $("btnReload").addEventListener("click", () => dispatch({ type: "reload" }));
  $("btnPrivate").addEventListener("click", () => dispatch({ type: "toggle_private" }));
  $("btnNewTab").addEventListener("click", () => {
    setSettings(false);
    dispatch({ type: "new_tab", url: null });
  });
  $("btnQuickFeedback").addEventListener("click", () => setSettings(true, "privacy"));
  $("btnConsole").addEventListener("click", () => setConsole(!app.consoleOpen));
  $("btnCloseConsole").addEventListener("click", () => setConsole(false));
  $("btnClearConsole").addEventListener("click", () => { app.logs = []; renderLogs(); });
  $("btnSettings").addEventListener("click", () => setSettings(!app.settingsOpen));
  $("btnCloseSettings").addEventListener("click", () => setSettings(false));

  document.querySelectorAll("[data-quick-url]").forEach((btn) => {
    btn.addEventListener("click", () => {
      dispatch({ type: "navigate", url: btn.dataset.quickUrl });
    });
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
    if (!prompt) {
      setMsg("aiMsg", "Describí primero qué función querés generar.", true);
      return;
    }
    const sel = $("aiProfileSelect").value;
    setMsg("aiMsg", "Consultando IA y validando contrato MiLLM v1.0...", false);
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
    if (!raw) {
      setMsg("moduleMsg", "Pegá primero el JSON del módulo.", true);
      return;
    }
    setMsg("moduleMsg", "Validando e instalando en cuarentena (Trial)...", false);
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
    else if (action === "rollback" && window.confirm("¿Revertir el módulo «" + id + "» a la versión anterior?")) {
      dispatch({ type: "rollback_module", module_id: id });
    } else if (action === "remove" && window.confirm("¿Quitar el módulo «" + id + "» y borrar su storage local?")) {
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
    if (!id || !source) {
      setMsg("wasmMsg", "Completá el ID y el código WAT/WASM.", true);
      return;
    }
    dispatch({
      type: "wasm_register",
      module_id: id,
      source,
      is_base64: $("wasmIsBase64").checked
    });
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

  // ---- Backup cifrado ----
  $("btnBackupExport").addEventListener("click", () => {
    const pass = $("backupExportPass").value;
    $("backupExportPass").value = "";
    setMsg("backupMsg", "Exportando respaldo cifrado...", false);
    dispatch({
      type: "backup_export",
      path: $("backupExportPath").value.trim(),
      passphrase: pass
    });
  });
  $("btnBackupImport").addEventListener("click", () => {
    const path = $("backupImportPath").value.trim();
    const pass = $("backupImportPass").value;
    $("backupImportPass").value = "";
    if (!path) {
      setMsg("backupMsg", "Indicá la ruta del archivo .millm-backup.enc.", true);
      return;
    }
    if (!window.confirm("¿Restaurar el perfil local desde este respaldo cifrado?")) return;
    setMsg("backupMsg", "Descifrando, validando y restaurando...", false);
    dispatch({ type: "backup_import", path, passphrase: pass });
  });

  // ---- Privacidad, Telemetría y Feedback ----
  $("sleepTimeoutSelect").addEventListener("change", () => {
    dispatch({ type: "set_sleep_timeout", seconds: Number($("sleepTimeoutSelect").value) || 300 });
  });
  $("btnRefreshHistory").addEventListener("click", () => dispatch({ type: "get_history" }));
  $("btnClearHistory").addEventListener("click", () => {
    if (window.confirm("¿Borrar todo el historial local guardado en SQLite?")) {
      dispatch({ type: "clear_history" });
    }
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
    dispatch({
      type: "suggest_feature",
      title: $("fbTitle").value.trim(),
      description: $("fbDesc").value.trim(),
      open_tab: true
    });
  });
  $("btnSuggestCopy").addEventListener("click", () => {
    dispatch({
      type: "suggest_feature",
      title: $("fbTitle").value.trim(),
      description: $("fbDesc").value.trim(),
      open_tab: false
    });
  });

  // ---- Atajos de teclado ----
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && app.settingsOpen) {
      setSettings(false);
      return;
    }
    const ctrl = ev.ctrlKey || ev.metaKey;
    if (!ctrl) return;
    const key = ev.key.toLowerCase();
    if (key === "l" || key === "k") {
      ev.preventDefault();
      setSettings(false);
      $("omnibox").focus();
      $("omnibox").select();
    } else if (key === "t") {
      ev.preventDefault();
      setSettings(false);
      dispatch({ type: "new_tab", url: null });
    } else if (key === "w") {
      ev.preventDefault();
      if (app.activeTab) dispatch({ type: "close_tab", tab_id: app.activeTab });
    } else if (key === "`") {
      ev.preventDefault();
      setConsole(!app.consoleOpen);
    }
  });

  if (typeof ResizeObserver === "function") {
    const ro = new ResizeObserver(() => syncLayout());
    ro.observe($("chromeBar"));
    ro.observe($("tabStrip"));
    ro.observe($("consolePanel"));
    ro.observe($("statusBar"));
  }
  window.addEventListener("resize", syncLayout);

  // SDK de la Chrome UI (separado del SDK de contenido ui/sdk.js).
  window.MiLLM = {
    version: "1.0",
    log(message) { dispatch({ type: "log", message: String(message == null ? "" : message) }); },
    navigate(url) { dispatch({ type: "navigate", url: String(url) }); },
    newTab(url) { dispatch({ type: "new_tab", url: url ? String(url) : null }); }
  };

  // ----------------------------------------------------------------- inicio

  pushLog({
    ts_unix: nowSec(),
    level: "info",
    message: HAS_IPC
      ? "Chrome UI lista (Multi-WebView + IPC conectado)."
      : "Chrome UI en modo demo (sin IPC)."
  });
  $("engineText").textContent = "MiLLM Browser · Fases 1–5" + (HAS_IPC ? "" : " · demo");
  renderWidgets();
  renderModules();
  renderVault();
  renderWasm();
  dispatch({ type: "get_state" });
  dispatch({ type: "get_proxy_info" });
  dispatch({ type: "list_modules" });
  syncLayout();
})();
