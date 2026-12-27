// SDK de página de MiLLM Browser (window.MiLLM v1.0) + Escudo Nativo JS + Eco GPU H.264.
// Se inyecta ÚNICAMENTE en WebViews de contenido mediante with_initialization_script
// (nunca en la Chrome UI). Expone:
//   - MiLLM.log(texto)
//   - MiLLM.css(css, idOpcional)
//   - MiLLM.storage.get(clave) -> Promise<string | null>
//   - MiLLM.storage.set(clave, valor) -> Promise<void>
//   - MiLLM.storage.remove(clave) -> Promise<boolean>
(function () {
  "use strict";
  if (window.MiLLM && window.MiLLM.__pageSdk) return;

  var bootCfg = (window.__MILLM_BOOT_CFG && typeof window.__MILLM_BOOT_CFG === "object")
    ? window.__MILLM_BOOT_CFG
    : { eco_gpu: true, youtube_h264: false, youtube_lite: true, rules: [] };
  try { delete window.__MILLM_BOOT_CFG; } catch (_) {}

  var pending = Object.create(null);
  var seq = 0;
  var shieldLogsSent = 0;
  var safeStringify = JSON.stringify;
  var safePostMessage =
    window.ipc && typeof window.ipc.postMessage === "function"
      ? window.ipc.postMessage.bind(window.ipc)
      : null;

  function post(payload) {
    try {
      var serialized = safeStringify(payload);
      if (safePostMessage) {
        safePostMessage(serialized);
        return true;
      }
      if (!window.ipc || typeof window.ipc.postMessage !== "function") {
        return false;
      }
      window.ipc.postMessage(serialized);
      return true;
    } catch (_) {
      return false;
    }
  }

  function injectCss(cssText, tag) {
    var text = String(cssText == null ? "" : cssText);
    var key = String(tag || "default");
    function apply() {
      try {
        var root = document.head || document.documentElement;
        if (!root) return false;
        var existing = document.querySelector('style[data-millm-css="' + key.replace(/"/g, "") + '"]');
        if (!existing) {
          existing = document.createElement("style");
          existing.setAttribute("data-millm-css", key);
          root.appendChild(existing);
        }
        existing.textContent = text;
        return true;
      } catch (_) {
        return false;
      }
    }
    if (!apply()) {
      document.addEventListener("DOMContentLoaded", apply, { once: true });
    }
  }

  // ---------------- YouTube Ultra-Liviano (default ON) + H.264 opcional (default OFF para 1440p/4K) ----------------
  (function applyEcoGpuOptimizations() {
    var host = String(location.hostname || "").toLowerCase();
    var isYouTube =
      host === "youtube.com" ||
      host.endsWith(".youtube.com") ||
      host === "youtu.be" ||
      host.endsWith(".youtube-nocookie.com");
    if (!isYouTube) return;

    var ytLite = (typeof bootCfg.youtube_lite === "boolean") ? bootCfg.youtube_lite : true;
    var forceH264 = (typeof bootCfg.youtube_h264 === "boolean") ? bootCfg.youtube_h264 : false;

    if (forceH264) {
      function isHeavySoftwareCodec(mime) {
        var m = String(mime || "").toLowerCase();
        return m.indexOf("av01") !== -1 || m.indexOf("vp09") !== -1 || m.indexOf("vp9") !== -1;
      }
      try {
        if (window.MediaSource && typeof window.MediaSource.isTypeSupported === "function") {
          var origMse = window.MediaSource.isTypeSupported.bind(window.MediaSource);
          window.MediaSource.isTypeSupported = function (mime) {
            if (isHeavySoftwareCodec(mime)) return false;
            return origMse(mime);
          };
        }
        if (window.HTMLMediaElement && window.HTMLMediaElement.prototype && typeof window.HTMLMediaElement.prototype.canPlayType === "function") {
          var origCanPlay = window.HTMLMediaElement.prototype.canPlayType;
          window.HTMLMediaElement.prototype.canPlayType = function (mime) {
            if (isHeavySoftwareCodec(mime)) return "";
            return origCanPlay.call(this, mime);
          };
        }
      } catch (_) {}
    }

    if (ytLite) {
      // Quita ambient canvas (#cinematics 60fps), hover video previews y estanterías Shorts para ahorrar RAM/GPU.
      injectCss(
        "#cinematics, #cinematics canvas, ytd-watch-flexy #cinematics, #cinematics-container, " +
        "ytd-moving-thumbnail-renderer, #mouseover-overlay, #hover-overlays, " +
        "ytd-rich-shelf-renderer[is-shorts], ytd-reel-shelf-renderer { display: none !important; visibility: hidden !important; }",
        "eco-youtube"
      );
    }
  })();

  // ---------------- Escudo Nativo JS (fetch / XHR / sendBeacon en modo QUIC) ----------------
  (function applyNativeJsShield() {
    var rawRules = Array.isArray(bootCfg.rules) ? bootCfg.rules : [];
    if (!rawRules.length) return;

    var domainRules = [];
    var urlSubstrings = [];
    for (var i = 0; i < rawRules.length; i++) {
      var pat = String(rawRules[i] || "").trim().toLowerCase();
      if (!pat || pat[0] === "#") continue;
      if (pat.indexOf("||") === 0) {
        var d = pat.slice(2).replace(/\^+$/, "");
        if (d) domainRules.push({ domain: d, raw: rawRules[i] });
      } else if (pat.indexOf("*.") === 0) {
        var sd = pat.slice(2);
        if (sd) domainRules.push({ domain: sd, raw: rawRules[i] });
      } else if (pat.indexOf("/") !== -1 || pat.indexOf("*") !== -1) {
        var frag = pat.replace(/^\*+|\*+$/g, "");
        if (frag.length >= 4) urlSubstrings.push({ frag: frag, raw: rawRules[i] });
      } else {
        domainRules.push({ domain: pat, raw: rawRules[i] });
      }
    }
    if (!domainRules.length && !urlSubstrings.length) return;

    function matchBlocked(rawUrl) {
      try {
        var resolved = new URL(String(rawUrl || ""), location.href);
        if (resolved.protocol !== "http:" && resolved.protocol !== "https:") return null;
        var h = resolved.hostname.toLowerCase();
        for (var i = 0; i < domainRules.length; i++) {
          var dom = domainRules[i].domain;
          if (h === dom || (h.length > dom.length && h.endsWith("." + dom))) {
            return { host: h, rule: domainRules[i].raw };
          }
        }
        var full = resolved.href.toLowerCase();
        for (var j = 0; j < urlSubstrings.length; j++) {
          if (full.indexOf(urlSubstrings[j].frag) !== -1) {
            return { host: h, rule: urlSubstrings[j].raw };
          }
        }
      } catch (_) {}
      return null;
    }

    function notifyBlocked(hit) {
      if (shieldLogsSent >= 15) return;
      shieldLogsSent += 1;
      post({ type: "sdk_shield_blocked", host: hit.host, rule: hit.rule });
    }

    try {
      if (typeof window.fetch === "function") {
        var origFetch = window.fetch.bind(window);
        window.fetch = function (input, init) {
          var urlStr = (typeof input === "string")
            ? input
            : (input && typeof input.url === "string" ? input.url : String(input || ""));
          var hit = matchBlocked(urlStr);
          if (hit) {
            notifyBlocked(hit);
            return Promise.reject(new TypeError("Blocked by MiLLM Shield"));
          }
          return origFetch(input, init);
        };
      }
    } catch (_) {}

    try {
      if (window.XMLHttpRequest && window.XMLHttpRequest.prototype) {
        var origOpen = window.XMLHttpRequest.prototype.open;
        var origSend = window.XMLHttpRequest.prototype.send;
        window.XMLHttpRequest.prototype.open = function (method, url) {
          this.__millmBlocked = matchBlocked(url);
          if (this.__millmBlocked) {
            notifyBlocked(this.__millmBlocked);
            return origOpen.call(this, method, "about:blank", true);
          }
          return origOpen.apply(this, arguments);
        };
        window.XMLHttpRequest.prototype.send = function () {
          if (this.__millmBlocked) return;
          return origSend.apply(this, arguments);
        };
      }
    } catch (_) {}

    try {
      if (navigator && typeof navigator.sendBeacon === "function") {
        var origBeacon = navigator.sendBeacon.bind(navigator);
        navigator.sendBeacon = function (url, data) {
          var hit = matchBlocked(url);
          if (hit) {
            notifyBlocked(hit);
            return false;
          }
          return origBeacon(url, data);
        };
      }
    } catch (_) {}
  })();

  // ---------------- Pestañas perezosas (0 MB) + protección de formularios + scroll ----------------
  (function applyTabLifecycleHelpers() {
    function anchorUrlFromEvent(ev) {
      var target = ev.target;
      while (target && target !== document && target.tagName !== "A") {
        target = target.parentElement;
      }
      if (!target || !target.href) return null;
      var href = String(target.href);
      if (href.indexOf("http://") === 0 || href.indexOf("https://") === 0) return href;
      return null;
    }

    document.addEventListener("click", function (ev) {
      if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.button === 0) {
        var url = anchorUrlFromEvent(ev);
        if (url) {
          ev.preventDefault();
          ev.stopPropagation();
          post({ type: "sdk_open_background", url: url });
        }
      }
    }, true);

    document.addEventListener("auxclick", function (ev) {
      if (ev.button === 1) {
        var url = anchorUrlFromEvent(ev);
        if (url) {
          ev.preventDefault();
          ev.stopPropagation();
          post({ type: "sdk_open_background", url: url });
        }
      }
    }, true);

    var formDirtySent = false;
    function markDirty(val) {
      if (formDirtySent === val) return;
      formDirtySent = val;
      post({ type: "sdk_form_dirty", dirty: val });
    }
    document.addEventListener("input", function (ev) {
      var el = ev.target;
      if (!el) return;
      var tag = el.tagName;
      if (tag === "TEXTAREA" || el.isContentEditable || (tag === "INPUT" && el.type !== "search" && el.type !== "password")) {
        markDirty(true);
      }
    }, { passive: true, capture: true });
    document.addEventListener("submit", function () {
      markDirty(false);
    }, true);

    var scrollTimer = null;
    var lastScrollY = -1;
    window.addEventListener("scroll", function () {
      if (scrollTimer) clearTimeout(scrollTimer);
      scrollTimer = setTimeout(function () {
        var y = Math.max(0, Math.round(window.scrollY || 0));
        if (y !== lastScrollY) {
          lastScrollY = y;
          post({ type: "sdk_scroll_pos", scroll_y: y });
        }
      }, 1500);
    }, { passive: true });
  })();

  function sendLog(moduleId, message) {
    var text = String(message == null ? "" : message);
    try {
      console.log("[MiLLM" + (moduleId ? ":" + moduleId : "") + "] " + text);
    } catch (_) {}
    post({
      type: "sdk_log",
      module_id: moduleId || null,
      message: text
    });
  }

  function storageRequest(type, moduleId, token, key, value) {
    return new Promise(function (resolve, reject) {
      if (!moduleId || !token) {
        reject(new Error("MiLLM.storage solo está disponible para módulos Trusted con permiso storage:local."));
        return;
      }
      var k = String(key == null ? "" : key);
      if (!k) {
        reject(new Error("La clave de storage no puede estar vacía."));
        return;
      }
      seq += 1;
      var reqId = "sdk-" + seq + "-" + Date.now();
      var timer = setTimeout(function () {
        if (pending[reqId]) {
          delete pending[reqId];
          reject(new Error("Timeout esperando respuesta de MiLLM.storage."));
        }
      }, 8000);
      pending[reqId] = { resolve: resolve, reject: reject, timer: timer };
      var payload = {
        type: type,
        req_id: reqId,
        module_id: moduleId,
        token: token,
        key: k
      };
      if (type === "sdk_storage_set") {
        payload.value = String(value == null ? "" : value);
      }
      if (!post(payload)) {
        clearTimeout(timer);
        delete pending[reqId];
        reject(new Error("IPC de MiLLM no disponible en esta página."));
      }
    });
  }

  window.__millmSdkRecv = function (res) {
    if (!res || typeof res !== "object" || !res.req_id) return;
    var entry = pending[res.req_id];
    if (!entry) return;
    clearTimeout(entry.timer);
    delete pending[res.req_id];
    if (res.ok) {
      if ("value" in res) entry.resolve(res.value);
      else if ("removed" in res) entry.resolve(Boolean(res.removed));
      else entry.resolve();
    } else {
      entry.reject(new Error(String(res.error || "Error en MiLLM.storage")));
    }
  };

  function createModuleFacade(moduleId, token) {
    var modId = String(moduleId || "");
    var capToken = String(token || "");
    return Object.freeze({
      version: "1.0",
      moduleId: modId,
      log: function (message) {
        sendLog(modId, message);
      },
      css: function (cssText, tag) {
        injectCss(cssText, tag ? modId + ":" + tag : modId);
      },
      storage: Object.freeze({
        get: function (key) {
          return storageRequest("sdk_storage_get", modId, capToken, key);
        },
        set: function (key, value) {
          return storageRequest("sdk_storage_set", modId, capToken, key, value);
        },
        remove: function (key) {
          return storageRequest("sdk_storage_remove", modId, capToken, key);
        }
      })
    });
  }

  var rootApi = Object.freeze({
    version: "1.0",
    __pageSdk: true,
    __forModule: createModuleFacade,
    log: function (message) {
      sendLog(null, message);
    },
    css: function (cssText, tag) {
      injectCss(cssText, tag || "page");
    },
    storage: Object.freeze({
      get: function (key) {
        return storageRequest("sdk_storage_get", "", "", key);
      },
      set: function (key, value) {
        return storageRequest("sdk_storage_set", "", "", key, value);
      },
      remove: function (key) {
        return storageRequest("sdk_storage_remove", "", "", key);
      }
    })
  });

  try {
    Object.defineProperty(window, "MiLLM", {
      value: rootApi,
      writable: false,
      configurable: false
    });
  } catch (_) {
    try {
      window.MiLLM = rootApi;
    } catch (_) {}
  }
})();
