// SDK de página de MiLLM Browser (window.MiLLM v1.0).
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

  var pending = Object.create(null);
  var seq = 0;
  // Snapshot referencias nativas antes de que el script de la pagina pueda sobrescribirlas.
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
