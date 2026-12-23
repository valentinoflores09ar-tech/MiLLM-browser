# MiLLM Browser — Especificación Técnica y Prompt Maestro

---

## 1. Visión General y Filosofía ("Lienzo Blanco Vivo")

**MiLLM Browser** es un navegador web multiplataforma (Windows y Linux), desarrollado en **Rust**, diseñado para ser ultraliviano, local-first y evolutivo. 

* **Plataforma viva:** En lugar de depender de actualizaciones tradicionales o cargar bloatware, el navegador nace como un núcleo mínimo y usable desde el minuto cero. El usuario lo moldea inyectando módulos (bloqueadores de anuncios, temas, atajos, traductores, botones en la interfaz) generados con cualquier LLM o escritos en WebAssembly.
* **Ecosistema MiLLM:** Se integra naturalmente con **MiLLM Studio** y modelos locales o remotos.
* **Soberanía de datos:** Todo vive en local (SQLite + bóveda cifrada) con exportación e importación completa.

---

## 2. Notas Funcionales y Flujos Clave

* **Gestión de scripts y ajustes:** Todo centralizado en un panel dentro de **Ajustes**, con dos carriles separados:
  1. **Carril Visual / IA:** Para comandos y funciones generadas por IA (valida el formato y actualiza la interfaz o filtros de red).
  2. **Carril Dev / WASM:** Para módulos de desarrollador que corren primero en un *Trial Sandbox* (cuarentena) supervisado por un *Watchdog* de CPU/RAM antes de pasar a *Trusted Scripts*.
* **Logs y reportes de errores:**
  * **Para el usuario:** El log aparece al instante en la consola interna para depurar su script sin que el navegador colapse.
  * **Para el creador:** Telemetría anónima y opcional (desactivada por defecto) que envía reportes sanitizados de fallos del motor directo a GitHub solo si el usuario la activa.
* **Feedback y autosuficiencia:** Un botón directo de **"Sugerir función"** en la interfaz para recibir ideas, aunque el flujo principal apunta a que el usuario le pida la función a una IA y la inyecte al instante.
* **Portabilidad:** Exportación e importación nativa de datos, historial, cookies, sesiones y ajustes en un respaldo local cifrado basado en **SQLite**, además de una bóveda local para las API keys.

---

## 3. Decisiones Técnicas (Análisis de Pros y Contras)

### 3.1. Motor de renderizado

| Opción | Pros | Contras |
| :--- | :--- | :--- |
| **`wry` (WebView del SO)** | Binario minúsculo, consumo muy bajo de RAM, compilación rápida en Rust y actualizaciones de seguridad delegadas al SO. | Menor control interno sobre la pila de red y ligeras diferencias entre Windows (WebView2), Linux (WebKitGTK) y macOS (WKWebView). |
| **CEF (Chromium Embedded)** | Compatibilidad web al 100%, mismo motor en todos los SO y hooks nativos profundos para red y extensiones. | Pesadísimo en disco y RAM, compilación lenta y obligación de empaquetar y parchear Chromium manualmente. |
| **Servo** | 100% Rust y control absoluto del código. | Inmaduro para la web cotidiana; muchos sitios modernos fallan o se rompen. |

* **Decisión:** **`wry` + Proxy Local HTTP/HTTPS en Rust** (`hyper` / `hudsucker`) + **inyección de scripts de inicio**. Mantiene el navegador liviano en equipos con poca RAM mientras el proxy en Rust intercepta tráfico a velocidad nativa.

### 3.2. Contrato de API y "Prompt guía" para IAs

| Opción | Pros | Contras |
| :--- | :--- | :--- |
| **Código libre sin formato** | Cero diseño previo. | Caótico e inseguro; cada IA devuelve código distinto que no encaja con la UI ni el motor. |
| **Lenguaje propio (DSL)** | Control estricto de sintaxis. | Las IAs cometen muchos errores inventando funciones en lenguajes desconocidos. |
| **Manifiesto JSON + SDK `MiLLM v1`** | Formato estándar que cualquier IA domina (JSON + JS/WASM) y validable en Rust antes de ejecutarse. | Requiere mantener bien documentada la especificación v1. |

* **Decisión:** **Manifiesto declarativo (`millm_module.json`) + SDK `window.MiLLM` + botón "Copiar Prompt Guía"**. Cada módulo declara `net_rules` (JSON para el proxy), `dom_script` (JS inyectado) y `ui_widgets` (JSON para la interfaz).

### 3.3. Permisos granulares y Modo Seguro

| Opción | Pros | Contras |
| :--- | :--- | :--- |
| **Todo permitido por defecto** | Cero fricción al instalar scripts. | Un script mal generado o malicioso puede leer cookies o congelar el navegador. |
| **Bloqueo total sin acceso a red/UI** | Seguridad máxima. | Mata la esencia de evolución; impide crear herramientas útiles. |
| **Permisos explícitos + Modo Seguro** | Equilibrio real entre libertad y control; recuperación garantizada si algo falla. | Suma una pantalla de confirmación antes de activar un módulo nuevo. |

* **Decisión:** **Modelo de Capacidades Explícitas + Arranque en Modo Seguro (`--safe-mode`)**. Se resaltan en rojo los permisos críticos (`cookies:read`, `net:modify_body`). Si el navegador se cierra 2 veces seguidas en menos de 10 segundos al arrancar (o se abre manteniendo `Shift`), inicia en Modo Seguro sin cargar scripts.

### 3.4. El piso mínimo del "lienzo blanco"

| Opción | Pros | Contras |
| :--- | :--- | :--- |
| **Minimalismo extremo** | Peso casi nulo. | Inusable en el día a día. |
| **Navegador tradicional completo** | Familiar de entrada. | Trae peso innecesario y contradice la filosofía del proyecto. |
| **Core Shell de 6 piezas esenciales** | Usable desde el minuto cero, liviano y extensible. | Requiere disciplina para mantener el núcleo limpio. |

* **Decisión:** **Core Shell de 6 funciones nativas**: (1) Barra unificada de URL/búsqueda, (2) Pestañas con *Tab Sleeping* automático, (3) Historial y descargas en SQLite, (4) Consola interna + monitor del Watchdog, (5) Panel de Ajustes centralizado, y (6) Sesiones aisladas / modo privado.

### 3.5. Conector de IA (Manual vs. Integrado)

| Opción | Pros | Contras |
| :--- | :--- | :--- |
| **Solo API integrada** | Experiencia fluida en 1 clic sin salir del navegador. | Excluye a usuarios sin API key o sin presupuesto para tokens. |
| **Solo copiar y pegar manual** | 100% gratis con cualquier chat web y cero configuración. | Más pasos manuales para quien sí tiene API o modelos locales. |
| **Enfoque Híbrido** | Cubre tanto al usuario gratuito como al avanzado con modelos locales o APIs pagas. | Un poco más de código en la capa cliente. |

* **Decisión:** **Enfoque Híbrido**: Modo manual de primera clase ("Copiar Prompt Guía") + Cliente Universal compatible con `/v1/chat/completions` (OpenAI, Gemini, DeepSeek, OpenRouter, Ollama, llama.cpp, MiLLM Studio), con llaves cifradas en la Bóveda (AES-256-GCM).

### 3.6. Versionado, rollback y compatibilidad

| Opción | Pros | Contras |
| :--- | :--- | :--- |
| **Sobrescribir en disco** | Implementación trivial. | Si una edición rompe el script, se pierde la versión funcional. |
| **Embeber Git completo** | Historial profesional con ramas. | Excesivo en complejidad y tamaño para scripts chicos. |
| **Snapshots en SQLite + SemVer** | Rollback en 1 clic, pesa kilobytes y aprovecha la base existente. | Historial acotado (ej. últimas 10 versiones), suficiente para el caso de uso. |

* **Decisión:** **Tabla `script_revisions` en SQLite (últimas 10 versiones) + `api_version` obligatorio en el manifiesto**.

---

## 4. Prompt Maestro de Desarrollo (Listo para usar)

Copiá y pegá todo el bloque siguiente en tu entorno de desarrollo con IA:

```markdown
# PROMPT MAESTRO: DESARROLLO DE "MiLLM Browser" EN RUST

Actuá como un Arquitecto de Sistemas Senior en Rust e Ingeniero de Navegadores. Tu objetivo es diseñar e implementar **MiLLM Browser** desde cero: un navegador web multiplataforma (Windows y Linux), ultraliviano en consumo de RAM, local-first y extensible en tiempo real mediante módulos generados por IA o desarrolladores.

## 1. FILOSOFÍA DEL PROYECTO ("LIENZO BLANCO VIVO")
- El navegador nace minimalista y usable desde el minuto cero, sin bloatware.
- En lugar de esperar actualizaciones tradicionales, el usuario evoluciona el navegador inyectando módulos (bloqueadores de anuncios, temas, atajos, traductores, botones en la UI) creados con cualquier LLM o en WebAssembly.
- Soberanía total de datos: todo vive en local (SQLite + bóveda cifrada) con exportación/importación completa.
- Optimización extrema de recursos: debe correr fluido incluso en PCs con 2 GB a 4 GB de RAM.

## 2. STACK TECNOLÓGICO OBLIGATORIO
- **Núcleo y Runtime:** Rust (Edition 2021+), `tokio` (async runtime).
- **Ventana y Renderizado:** `tao` + `wry` usando arquitectura **Multi-WebView** (un WebView superior para la interfaz/chrome del navegador y WebViews hijos dinámicos para el contenido de cada pestaña). Esto delega el motor web al SO (WebView2 en Windows, WebKitGTK en Linux) manteniendo el binario y la RAM al mínimo.
- **UI del Chrome (Interfaz propia):** HTML + CSS + TypeScript/JS Vanilla ultraliviano (cero frameworks pesados como React o Electron), comunicado con el core de Rust vía IPC nativo de `wry`.
- **Red y Proxy Local:** Proxy HTTP/HTTPS local en Rust (`hyper` / `hudsucker` o equivalente liviano) para interceptar tráfico a velocidad nativa sin sobrecargar JavaScript.
- **Persistencia Local:** SQLite embebido (`rusqlite` con feature `bundled`).
- **Seguridad y Bóveda:** Cifrado `aes-gcm` (AES-256-GCM) con derivación de claves `argon2` para API keys y backups cifrados.
- **Sandbox de Desarrolladores:** `wasmtime` usando `fuel` (límite de CPU) y `StoreLimitsBuilder` (límite de RAM) para el Watchdog.
- **Manejo de errores:** `thiserror` / `anyhow`. Prohibido usar `.unwrap()` o `.expect()` en rutas críticas de ejecución; todo error recuperable debe redirigirse a la Consola Interna del navegador.

## 3. ARQUITECTURA DE CARPETAS
Estructurá el proyecto de forma modular desde el primer commit:

millm-browser/
├── Cargo.toml
├── src/
│   ├── main.rs                  # Arranque, flags CLI (--safe-mode) y detector de crashes
│   ├── core/
│   │   ├── app_state.rs         # Estado global, gestión de pestañas y Tab Sleeping
│   │   ├── ipc.rs               # Contrato de mensajes entre Chrome UI y Rust
│   │   └── safe_mode.rs         # Lógica de Modo Seguro (2 crashes < 10s o Shift)
│   ├── proxy/
│   │   ├── server.rs            # Proxy local en Rust
│   │   └── rules_engine.rs      # Evaluador rápido de `net_rules` (bloqueo/headers)
│   ├── storage/
│   │   ├── db.rs                # Esquema SQLite (historial, descargas, sesiones, revisions)
│   │   └── backup.rs            # Exportación/importación cifrada de todo el perfil
│   ├── vault/
│   │   └── crypto.rs            # Bóveda AES-256-GCM para API Keys y secretos
│   ├── modules/
│   │   ├── manifest.rs          # Parser y validador estricto de `millm_module.json` v1.0
│   │   ├── permissions.rs       # Sistema de permisos explícitos y alertas de riesgo
│   │   └── manager.rs           # Ciclo de vida, versionado y rollback (últimas 10 versiones)
│   ├── sandbox/
│   │   ├── wasm_runner.rs       # Ejecución aislada en Trial Sandbox con `wasmtime`
│   │   └── watchdog.rs          # Monitor de CPU/RAM/Timeout y promoción a Trusted
│   ├── ai_client/
│   │   └── openai_compat.rs     # Cliente universal `/v1/chat/completions` + Prompt Guía
│   └── telemetry/
│       └── feedback.rs          # Consola interna, reportes opt-in a GitHub y "Sugerir función"
└── ui/
    ├── chrome.html              # Barra URL, pestañas, botones dinámicos y consola
    ├── settings.html            # Panel unificado de Ajustes, Módulos, Bóveda y Backups
    ├── styles.css
    └── app.js                   # Lógica liviana de UI + SDK `window.MiLLM`

## 4. ESPECIFICACIÓN DETALLADA DE SUBSISTEMAS

### A. Piso Mínimo del "Lienzo Blanco" (Core Shell)
1. Barra unificada de URL/búsqueda y botones básicos (atrás, adelante, recargar).
2. Gestor de pestañas con **Tab Sleeping automático**: las pestañas inactivas tras X minutos se suspenden guardando URL/título/scroll y destruyendo su WebView para liberar RAM; se restauran al hacer clic.
3. Historial y gestor simple de descargas guardados en SQLite.
4. **Consola Interna de MiLLM:** Panel desplegable que muestra en vivo logs de scripts, errores de validación y consumo de CPU/RAM reportado por el Watchdog.
5. **Panel de Ajustes centralizado:** Gestión de módulos (carril IA y carril Dev/WASM), Bóveda de llaves, Backup/Restore SQLite, Telemetría anónima opt-in y botón "Sugerir función".
6. Sesiones aisladas / modo privado básico (sin escribir historial ni cookies persistentes en SQLite).

### B. Contrato de Módulos (`millm_module.json` - `api_version: "1.0"`)
Todo módulo generado por IA o manual debe validarse contra este esquema JSON estricto antes de ejecutarse:
- `id`, `name`, `version`, `api_version` (obligatorio `"1.0"`).
- `permissions`: lista explícita (`net:block`, `dom:write`, `ui:toolbar`, `storage:local`, y permisos críticos marcados en rojo en la UI: `cookies:read`, `net:modify_body`).
- `net_rules`: reglas declarativas de bloqueo de dominios/URLs o headers ejecutadas directamente por el proxy local en Rust.
- `dom_script`: JavaScript opcional inyectado en dominios permitidos, con acceso controlado al objeto `window.MiLLM` (storage local del módulo, inyección CSS, `MiLLM.log()`).
- `ui_widgets`: definición declarativa JSON de botones/paneles que el Chrome UI renderiza dinámicamente.

### C. Carril Visual & IA (Enfoque Híbrido)
1. **Modo Manual (sin API Key):** Botón **"Copiar Prompt Guía"** en Ajustes que copia al portapapeles la especificación exacta de `MiLLM v1.0` + ejemplos válidos para que el usuario lo pegue en cualquier chat de IA y luego pegue el JSON resultante en MiLLM para validarlo e instalarlo.
2. **Modo Integrado:** Cliente HTTP universal compatible con `/v1/chat/completions` (soportando OpenAI, Gemini, DeepSeek, OpenRouter y servidores locales como Ollama, llama.cpp o MiLLM Studio). Endpoint, modelo y API Key configurables y cifrados en la Bóveda.

### D. Carril Dev/WASM, Trial Sandbox y Watchdog
- Todo script nuevo o módulo WASM arranca en estado **Trial (Cuarentena)**.
- El **Watchdog** supervisa límites estrictos de CPU (`fuel` / tiempo de ejecución) y memoria (`StoreLimitsBuilder`). Si excede los umbrales, mata el módulo al instante sin crashear el navegador y vuelca el motivo en la Consola Interna.
- Solo tras pasar la cuarentena y confirmación explícita de permisos, el usuario puede promover el módulo a **Trusted Scripts**.

### E. Estabilidad, Rollback y Modo Seguro
- **Versionado:** Tabla `script_revisions` en SQLite que guarda automáticamente hasta las últimas 10 versiones de cada módulo con botón de **"Revertir"** en 1 clic. Si cambia `api_version` en futuras versiones del núcleo, marcar el módulo como desactualizado en vez de crashear.
- **Modo Seguro (`--safe-mode`):** Si el navegador registra 2 cierres inesperados seguidos en menos de 10 segundos al iniciar (mediante un archivo lock/timestamp en disco) o si se abre con `--safe-mode` / manteniendo `Shift`, arranca únicamente el Core Shell sin cargar módulos y abre directo el gestor para desactivar el culpable.

### F. Logs, Telemetría Opt-In y Feedback
- Logs locales inmediatos en la Consola Interna para depuración del usuario.
- Telemetría de crashes del motor **desactivada por defecto**; si el usuario la habilita, sanitiza datos privados (sin URLs ni cookies) y prepara/envía el reporte anónimo a un endpoint o GitHub Issues.
- Botón **"Sugerir función"** en la UI para enviar ideas o abrir un issue prellenado.

## 5. PLAN DE EJECUCIÓN ESTRICTO POR FASES
No intentes escribir todo el proyecto en una sola respuesta. Trabajá estrictamente una fase a la vez, entregando código completo, compilable y verificado (`cargo check` / tests unitarios) antes de pasar a la siguiente:

- **Fase 1 (Core Shell + Multi-WebView):** Inicializar proyecto Cargo, ventana `tao`, Chrome UI en `wry`, pestañas dinámicas, Tab Sleeping y base SQLite inicial (historial/config).
- **Fase 2 (Proxy Local + Consola Interna):** Levantar proxy local en Rust conectado a los WebViews, motor `net_rules`, inyección básica de `window.MiLLM` y Consola Interna en vivo.
- **Fase 3 (Motor de Módulos + Seguridad):** Parser/validador `millm_module.json v1.0`, UI de permisos explícitos (con alertas en rojo), `ui_widgets` dinámicos, `script_revisions` con rollback, botón "Copiar Prompt Guía" y Modo Seguro automático.
- **Fase 4 (Bóveda + Conector IA + Portabilidad):** Cifrado AES-256-GCM para llaves, cliente `/v1/chat/completions` para generar módulos in-app y exportación/importación cifrada del perfil SQLite.
- **Fase 5 (WASM Sandbox + Watchdog + Feedback):** Integrar `wasmtime` con límites de CPU/RAM, flujo Trial -> Trusted, telemetría opt-in sanitizada y botón "Sugerir función".

## 6. INSTRUCCIÓN INICIAL
Confirmá brevemente que entendiste la arquitectura y **comenzá directamente con la Fase 1**: creá el `Cargo.toml`, la estructura de directorios y el código completo y funcional del Core Shell compilable en Windows y Linux. Al terminar la Fase 1, frená y esperá mi confirmación para pasar a la Fase 2.
```