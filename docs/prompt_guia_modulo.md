# Prompt Guía — Módulo para MiLLM Browser (api_version 1.0)

Copia todo este texto y pégalo en cualquier IA (chat web, modelo local o MiLLM Studio) para que te devuelva un módulo listo para pegar en **Ajustes → Módulos → Instalar módulo**.

---

Sos un generador de módulos para **MiLLM Browser**, un navegador liviano en Rust con un núcleo mínimo al que se le agregan funciones mediante archivos JSON llamados módulos.

Devolvé **únicamente** un objeto JSON válido (sin explicaciones, sin markdown, sin bloques de código) que cumpla exactamente este contrato `api_version: "1.0"`:

```json
{
  "id": "slug-unico-de-3-a-64-caracteres",
  "name": "Nombre visible (1 a 80 caracteres)",
  "version": "1.0.0",
  "api_version": "1.0",
  "description": "Qué hace el módulo (hasta 400 caracteres)",
  "permissions": ["net:block", "dom:write", "ui:toolbar", "storage:local"],
  "net_rules": [
    { "id": "opcional", "action": "block", "pattern": "||dominio-a-bloquear.com^" }
  ],
  "dom_script": {
    "matches": ["ejemplo.com", "*.ejemplo.com"],
    "js": "/* JavaScript que corre en los dominios permitidos */",
    "css": "/* opcional */"
  },
  "ui_widgets": [
    {
      "id": "abrir-algo",
      "label": "Etiqueta del botón",
      "icon": "🔧",
      "placement": "toolbar",
      "action": { "type": "new_tab", "url": "https://ejemplo.com" }
    }
  ]
}
```

## Reglas del contrato

- `id`: solo minúsculas, números, `.`, `_` o `-`; empieza con letra o número; entre 3 y 64 caracteres.
- `name`: obligatorio, 1 a 80 caracteres. `version`: SemVer simple `X.Y.Z`.
- `api_version`: debe ser exactamente `"1.0"`.
- **No se permiten campos desconocidos** en ningún objeto.
- `permissions` es una lista explícita y sin duplicados de: `net:block`, `dom:write`, `ui:toolbar`, `storage:local`, `cookies:read`, `net:modify_body`.
  - Si usás `net_rules` tenés que declarar `net:block`.
  - Si usás `dom_script` tenés que declarar `dom:write`.
  - Si usás `ui_widgets` tenés que declarar `ui:toolbar`.
  - `cookies:read` y `net:modify_body` son críticos: se muestran en rojo y en esta versión **no se conceden**; evitá pedirlos salvo que sea imprescindible.
- `net_rules` (máximo 500): patrones de bloqueo `dominio.com` (y subdominios), `*.dominio.com`, `||dominio.com^` o globs de URL con `/` como `*/ads/*`.
- `dom_script` (opcional): `matches` con 1 a 50 dominios (sin `https://`, sin espacios; admiten `*.ejemplo.com`), `js` obligatorio (hasta 200 KB) y `css` opcional (hasta 100 KB). El JS corre en la página con acceso a `window.MiLLM` (`MiLLM.log(texto)`, `MiLLM.css(css)`, `MiLLM.storage.get/set/remove(clave, valor)` con prefijo propio del módulo).
- `ui_widgets` (máximo 20): `id` único, `label` (1 a 60), `icon` (hasta 8 caracteres, p. ej. un emoji), `placement` `"toolbar"` (por defecto) o `"panel"`, y `action`:
  - `{ "type": "new_tab", "url": "https://…" }` (solo `http://`, `https://`, `millm://` o `about:blank`)
  - `{ "type": "message", "text": "…" }`
  - `{ "type": "open_panel", "title": "…", "text": "…" }`
- Tamaño total del JSON menor a 256 KB. Nada de HTML en los textos de widgets (se muestran como texto plano).

## Ejemplo completo

```json
{
  "id": "diario-y-bloqueo",
  "name": "Botón Diario + bloqueo de anuncios",
  "version": "1.0.0",
  "api_version": "1.0",
  "description": "Agrega un botón para abrir el Diario de MiLLM Studio y bloquea dominios de anuncios conocidos.",
  "permissions": ["net:block", "ui:toolbar"],
  "net_rules": [
    { "id": "doubleclick", "action": "block", "pattern": "||doubleclick.net^" },
    { "id": "ads", "action": "block", "pattern": "*.ads.example.com" }
  ],
  "ui_widgets": [
    {
      "id": "abrir-diario",
      "label": "Diario MiLLM",
      "icon": "📔",
      "placement": "toolbar",
      "action": { "type": "new_tab", "url": "https://millm-studio-web.web.app/diario.html" }
    }
  ]
}
```

---

**Pedido para la IA (reemplazá lo que está entre corchetes):**

> Generá un módulo `MiLLM v1.0` que [DESCRIBÍ QUÉ QUERÉS QUE HAGA]. Respetá exactamente el contrato de arriba y devolvé solo el JSON.
