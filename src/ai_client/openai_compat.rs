//! Cliente universal multi-proveedor (OpenAI `/v1/chat/completions` + Claude `/v1/messages`).
//!
//! Proveedores soportados de fábrica:
//! - **DeepSeek** (`deepseek-chat`, `deepseek-reasoner`)
//! - **Claude / Anthropic** (`https://api.anthropic.com/v1/messages`, `x-api-key`)
//! - **OpenAI** (`gpt-4o-mini`, `gpt-4o`, `o3-mini`)
//! - **Google Gemini** (`/v1beta/openai/chat/completions`, `gemini-2.5-flash`)
//! - **OpenRouter** (`openrouter/auto` y cientos de modelos)
//! - **Groq**, **Mistral**, **xAI (Grok)**
//! - **Motores locales** sin API key: MiLLM Studio (`127.0.0.1:7860`), Ollama (`11434`), llama.cpp (`8080`).

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

use crate::core::app_state::normalize_search_engine;
use crate::modules::manifest::{self, ModuleManifest};
use crate::modules::prompt_guide::PROMPT_GUIDE;

const HTTP_TIMEOUT_SECS: u64 = 90;
const MAX_PROMPT_CHARS: usize = 4_000;
const MAX_CHAT_TURNS: usize = 14;
const MAX_TURN_CHARS: usize = 8_000;
const MAX_PAGE_CONTEXT_CHARS: usize = 6_000;
const MAX_CUSTOM_CSS_BYTES: usize = 8_192;
const ANTHROPIC_VERSION: &str = "2023-06-01";

const CANVAS_ASSISTANT_SYSTEM_PROMPT: &str = "\
Sos el copiloto integrado de MiLLM Browser, un navegador ultraliviano en Rust concebido como un «lienzo en blanco vivo» que el usuario puede personalizar conversando.\n\
Respondé siempre en español claro y conciso.\n\
\n\
Tenés 3 capacidades:\n\
1. **Conversar y analizar la pestaña actual**: si recibís contexto de la página abierta, usalo para resumir, explicar código o responder preguntas.\n\
2. **Modificar la interfaz del navegador en vivo (Lienzo Vivo)**: cuando el usuario pida cambiar colores, tema visual, título de Nueva Pestaña, barra compacta, barra de marcadores, buscador predeterminado o agregar accesos rápidos, incluí al final de tu respuesta un bloque ```millm-canvas con JSON válido siguiendo este esquema:\n\
```millm-canvas\n\
{\n\
  \"reset\": false,\n\
  \"brand_title\": \"MiLLM Browser\",\n\
  \"search_engine\": \"google\",\n\
  \"bookmarks_bar\": true,\n\
  \"theme\": {\n\
    \"name\": \"Nombre del tema\",\n\
    \"bg\": \"#090b10\",\n\
    \"bg_top\": \"#07090d\",\n\
    \"bg_elev\": \"#0f131b\",\n\
    \"surface\": \"#151b26\",\n\
    \"ink\": \"#eef2f7\",\n\
    \"accent\": \"#38bdf8\",\n\
    \"accent2\": \"#ff6b2b\",\n\
    \"compact_bar\": false,\n\
    \"custom_css\": \"\"\n\
  },\n\
  \"add_shortcuts\": [\n\
    { \"label\": \"Nombre\", \"url\": \"https://ejemplo.com\" }\n\
  ]\n\
}\n\
```\n\
Incluí solo los campos que el usuario pidió cambiar (no uses `@import` ni `url(...)` en `custom_css`). Si pide volver al diseño original, devolvé `{\"reset\": true}`.\n\
\n\
3. **Crear módulos persistentes para páginas web o botones de barra (`millm_module.json` v1.0)**: solo cuando el usuario pida bloquear dominios/anuncios, inyectar JS/CSS en un sitio específico (ej. ocultar Shorts en YouTube, modo lectura) o crear un botón widget en la barra, incluí un bloque ```millm-module con JSON estricto v1.0:\n\
- Campos permitidos: `id` (3..64 `[a-z0-9._-]`), `name`, `version` (`\"1.0.0\"`), `api_version` (`\"1.0\"`), `description`, `permissions` (`\"net:block\"`, `\"dom:write\"`, `\"ui:toolbar\"`, `\"storage:local\"`), `net_rules` (`[{\"action\":\"block\",\"pattern\":\"||dominio.com^\"}]`), `dom_script` (`{\"matches\":[\"youtube.com\",\"*.youtube.com\"],\"js\":\"...\",\"css\":\"...\"}`), `ui_widgets` (`[{\"id\":\"...\",\"label\":\"...\",\"icon\":\"\",\"placement\":\"toolbar\",\"action\":{\"type\":\"new_tab\",\"url\":\"https://...\"}}]`).\n\
- Declarar `dom:write` si hay `dom_script`, `net:block` si hay `net_rules`, y `ui:toolbar` si hay `ui_widgets`. Sin campos extra.";

#[derive(Debug, Error)]
pub enum AiClientError {
    #[error("endpoint inválido: usá una URL http:// o https:// válida")]
    InvalidEndpoint,
    #[error("el modelo no puede estar vacío")]
    InvalidModel,
    #[error("el pedido está vacío o supera el límite permitido ({MAX_PROMPT_CHARS} caracteres)")]
    InvalidPrompt,
    #[error("falta configurar la API Key para el proveedor {0}")]
    MissingApiKey(String),
    #[error("error de red o HTTP al consultar la IA: {0}")]
    Http(String),
    #[error("el servidor de IA respondió error HTTP {status}: {body}")]
    ApiStatus { status: u16, body: String },
    #[error("respuesta JSON de la IA inválida: {0}")]
    InvalidResponse(String),
    #[error("la respuesta de la IA no contiene un objeto JSON de módulo válido: {0}")]
    InvalidModuleJson(String),
}

pub struct AiRequestConfig {
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
}

impl Drop for AiRequestConfig {
    fn drop(&mut self) {
        if let Some(key) = &mut self.api_key {
            key.zeroize();
        }
    }
}

impl fmt::Debug for AiRequestConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiRequestConfig")
            .field("provider", &self.provider)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct GeneratedModule {
    pub manifest: ModuleManifest,
    pub pretty_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiChatTurn {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PageContextInput {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CanvasShortcut {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CanvasThemePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg_top: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg_elev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_bar: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_css: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CanvasPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<CanvasThemePatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmarks_bar: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_shortcuts: Vec<CanvasShortcut>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AiChatResult {
    pub reply: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_patch: Option<CanvasPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_manifest_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_name: Option<String>,
}

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest {
    model: String,
    temperature: f32,
    messages: Vec<ChatMessage>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
}

#[derive(Debug, Deserialize)]
struct ChatChoiceMessage {
    content: Option<String>,
}

#[derive(Debug, Serialize)]
struct AnthropicRequest {
    model: String,
    max_tokens: u32,
    temperature: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    messages: Vec<ChatMessage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicResponse {
    content: Vec<AnthropicBlock>,
}

#[derive(Debug, Deserialize)]
struct AnthropicBlock {
    #[serde(rename = "type")]
    block_type: String,
    #[serde(default)]
    text: Option<String>,
}

pub fn validate_endpoint(raw: &str) -> Result<String, AiClientError> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        || trimmed.contains(char::is_whitespace)
        || trimmed.len() <= 10
    {
        return Err(AiClientError::InvalidEndpoint);
    }
    Ok(trimmed.to_string())
}

fn is_anthropic_native(provider: &str, endpoint: &str) -> bool {
    let p = provider.trim().to_ascii_lowercase();
    let e = endpoint.trim().to_ascii_lowercase();
    e.contains("api.anthropic.com/v1/messages")
        || ((p == "claude" || p == "anthropic") && !e.contains("/chat/completions"))
}

fn is_cloud_requiring_key(endpoint: &str) -> bool {
    let lower = endpoint.trim().to_ascii_lowercase();
    lower.starts_with("https://")
        && !lower.contains("127.0.0.1")
        && !lower.contains("localhost")
}

/// Elimina bloques `<think>...</think>` emitidos por modelos razonadores (DeepSeek R1 / MiLLM / Qwen).
fn strip_think_blocks(raw: &str) -> String {
    let mut out = raw.to_string();
    loop {
        let lower = out.to_ascii_lowercase();
        let Some(start) = lower.find("<think>") else {
            break;
        };
        if let Some(rel_end) = lower[start + 7..].find("</think>") {
            let end = start + 7 + rel_end + 8;
            out.replace_range(start..end, "");
        } else {
            if let Some(brace) = out[start..].find('{') {
                out.replace_range(start..start + brace, "");
            } else {
                out.replace_range(start.., "");
            }
            break;
        }
    }
    out
}

/// Extrae el primer objeto JSON balanceado `{ ... }` respetando strings y escapes.
fn find_balanced_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let bytes = text.as_bytes();
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;

    for (rel_idx, &b) in bytes[start..].iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let end = start + rel_idx + 1;
                    return Some(&text[start..end]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Limpia la salida textual de un LLM, extrae el JSON y valida contra `millm_module.json` v1.0.
pub fn parse_generated_module(raw_content: &str) -> Result<GeneratedModule, AiClientError> {
    let cleaned = strip_think_blocks(raw_content);
    let trimmed = cleaned.trim();
    let candidate = find_balanced_json_object(trimmed).ok_or_else(|| {
        AiClientError::InvalidModuleJson("no se encontró un objeto JSON `{...}`".to_string())
    })?;
    let manifest =
        manifest::parse_and_validate(candidate).map_err(AiClientError::InvalidModuleJson)?;
    let pretty_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| AiClientError::InvalidModuleJson(e.to_string()))?;
    Ok(GeneratedModule {
        manifest,
        pretty_json,
    })
}

/// Extrae el texto del primer choice de una respuesta `/v1/chat/completions`.
pub fn parse_chat_response(raw_body: &str) -> Result<String, AiClientError> {
    let parsed: ChatCompletionResponse = serde_json::from_str(raw_body)
        .map_err(|e| AiClientError::InvalidResponse(e.to_string()))?;
    let content = parsed
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message.content)
        .ok_or_else(|| {
            AiClientError::InvalidResponse("choices vacío o sin message.content".to_string())
        })?;
    Ok(content)
}

/// Extrae el texto de bloques `type == "text"` en una respuesta nativa de Claude (`/v1/messages`).
pub fn parse_anthropic_response(raw_body: &str) -> Result<String, AiClientError> {
    let parsed: AnthropicResponse = serde_json::from_str(raw_body)
        .map_err(|e| AiClientError::InvalidResponse(e.to_string()))?;
    let parts: Vec<String> = parsed
        .content
        .into_iter()
        .filter(|b| b.block_type == "text")
        .filter_map(|b| b.text)
        .filter(|t| !t.trim().is_empty())
        .collect();
    if parts.is_empty() {
        return Err(AiClientError::InvalidResponse(
            "respuesta de Claude sin bloques de texto".to_string(),
        ));
    }
    Ok(parts.join("\n"))
}

fn is_safe_css_color(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > 42 {
        return false;
    }
    if let Some(hex) = s.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let lower = s.to_ascii_lowercase();
    (lower.starts_with("rgb(") || lower.starts_with("rgba(") || lower.starts_with("hsl("))
        && lower.ends_with(')')
        && !lower.contains([';', '{', '}', '<', '>', '\\'])
        && !lower.contains("url(")
}

fn sanitize_color_opt(opt: Option<String>) -> Option<String> {
    opt.and_then(|c| {
        let trimmed = c.trim().to_string();
        if is_safe_css_color(&trimmed) {
            Some(trimmed)
        } else {
            None
        }
    })
}

fn sanitize_custom_css(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CUSTOM_CSS_BYTES {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Bloquear vectores de exfiltración CSS externa o scripts legacy.
    for forbidden in ["@import", "url(", "javascript:", "expression(", "</style"] {
        if lower.contains(forbidden) {
            return None;
        }
    }
    Some(trimmed.to_string())
}

fn is_safe_shortcut_url(raw: &str) -> bool {
    let u = raw.trim();
    (u.starts_with("https://") || u.starts_with("http://") || u.starts_with("millm://"))
        && !u.contains(char::is_whitespace)
        && u.chars().count() <= 400
}

/// Valida y sanea un `CanvasPatch` antes de aplicarlo o persistirlo en el Chrome UI.
pub fn sanitize_canvas_patch(patch: CanvasPatch) -> Option<CanvasPatch> {
    let reset = patch.reset.filter(|&r| r);
    let brand_title = patch.brand_title.and_then(|t| {
        let clean: String = t.trim().chars().take(40).collect();
        if clean.is_empty() {
            None
        } else {
            Some(clean)
        }
    });
    let search_engine = patch
        .search_engine
        .map(|e| normalize_search_engine(&e).to_string());
    let bookmarks_bar = patch.bookmarks_bar;

    let theme = patch.theme.and_then(|th| {
        let cleaned = CanvasThemePatch {
            name: th.name.and_then(|n| {
                let c: String = n.trim().chars().take(40).collect();
                if c.is_empty() { None } else { Some(c) }
            }),
            bg: sanitize_color_opt(th.bg),
            bg_top: sanitize_color_opt(th.bg_top),
            bg_elev: sanitize_color_opt(th.bg_elev),
            surface: sanitize_color_opt(th.surface),
            ink: sanitize_color_opt(th.ink),
            accent: sanitize_color_opt(th.accent),
            accent2: sanitize_color_opt(th.accent2),
            compact_bar: th.compact_bar,
            custom_css: th.custom_css.as_deref().and_then(sanitize_custom_css),
        };
        let any_field = cleaned.name.is_some()
            || cleaned.bg.is_some()
            || cleaned.bg_top.is_some()
            || cleaned.bg_elev.is_some()
            || cleaned.surface.is_some()
            || cleaned.ink.is_some()
            || cleaned.accent.is_some()
            || cleaned.accent2.is_some()
            || cleaned.compact_bar.is_some()
            || cleaned.custom_css.is_some();
        if any_field { Some(cleaned) } else { None }
    });

    let add_shortcuts: Vec<CanvasShortcut> = patch
        .add_shortcuts
        .into_iter()
        .filter_map(|sc| {
            let label: String = sc.label.trim().chars().take(32).collect();
            let url = sc.url.trim().to_string();
            if !label.is_empty() && is_safe_shortcut_url(&url) {
                Some(CanvasShortcut { label, url })
            } else {
                None
            }
        })
        .take(10)
        .collect();

    let has_anything = reset.is_some()
        || theme.is_some()
        || brand_title.is_some()
        || search_engine.is_some()
        || bookmarks_bar.is_some()
        || !add_shortcuts.is_empty();

    if has_anything {
        Some(CanvasPatch {
            reset,
            theme,
            brand_title,
            search_engine,
            bookmarks_bar,
            add_shortcuts,
        })
    } else {
        None
    }
}

/// Extrae un bloque ```tag ... ``` de un texto y devuelve `(texto_sin_bloque, contenido_bloque)`.
fn extract_fenced_block(text: &str, tag: &str) -> (String, Option<String>) {
    let fence_open = format!("```{tag}");
    let lower = text.to_ascii_lowercase();
    let Some(start) = lower.find(&fence_open) else {
        return (text.to_string(), None);
    };
    let after_tag = start + fence_open.len();
    let body_start = text[after_tag..]
        .find('\n')
        .map(|nl| after_tag + nl + 1)
        .unwrap_or(after_tag);
    if let Some(rel_close) = text[body_start..].find("```") {
        let inner = text[body_start..body_start + rel_close].trim().to_string();
        let block_end = body_start + rel_close + 3;
        let mut remaining = String::with_capacity(text.len());
        remaining.push_str(text[..start].trim_end());
        let tail = text[block_end..].trim_start();
        if !remaining.is_empty() && !tail.is_empty() {
            remaining.push_str("\n\n");
        }
        remaining.push_str(tail);
        (remaining, Some(inner))
    } else {
        let inner = text[body_start..].trim().to_string();
        (text[..start].trim_end().to_string(), Some(inner))
    }
}

/// Parsea la salida de una respuesta del asistente conversacional: extrae texto limpio,
/// parche opcional `millm-canvas` y manifiesto opcional `millm-module`.
pub fn parse_assistant_output(raw_content: &str) -> AiChatResult {
    let without_think = strip_think_blocks(raw_content);
    let (rest1, raw_canvas) = extract_fenced_block(&without_think, "millm-canvas");
    let (rest2, raw_module) = extract_fenced_block(&rest1, "millm-module");

    let canvas_patch = raw_canvas
        .as_deref()
        .and_then(find_balanced_json_object)
        .and_then(|j| serde_json::from_str::<CanvasPatch>(j).ok())
        .and_then(sanitize_canvas_patch);

    let parsed_mod = raw_module
        .as_deref()
        .and_then(|m| parse_generated_module(m).ok());

    let (module_manifest_json, module_name) = match parsed_mod {
        Some(gm) => (Some(gm.pretty_json), Some(gm.manifest.name)),
        None => (None, None),
    };

    let mut reply = rest2.trim().to_string();
    if reply.is_empty() {
        if canvas_patch.is_some() {
            reply = "Listo, apliqué la personalización sobre el lienzo del navegador.".to_string();
        } else if let Some(ref name) = module_name {
            reply = format!("Preparé el módulo «{name}» listo para activar.");
        }
    }

    AiChatResult {
        reply,
        canvas_patch,
        module_manifest_json,
        module_name,
    }
}

async fn call_llm_completion(
    config: &AiRequestConfig,
    system_prompt: &str,
    turns: Vec<ChatMessage>,
    temperature: f32,
) -> Result<String, AiClientError> {
    let endpoint = validate_endpoint(&config.endpoint)?;
    let model = config.model.trim();
    if model.is_empty() {
        return Err(AiClientError::InvalidModel);
    }
    let clean_key = config
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());

    if clean_key.is_none() && is_cloud_requiring_key(&endpoint) {
        let label = if config.provider.trim().is_empty() {
            "seleccionado"
        } else {
            config.provider.trim()
        };
        return Err(AiClientError::MissingApiKey(label.to_string()));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .user_agent(concat!("MiLLM-Browser/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| AiClientError::Http(e.to_string()))?;

    let use_anthropic = is_anthropic_native(&config.provider, &endpoint);
    let mut req = if use_anthropic {
        let anthropic_turns: Vec<ChatMessage> = turns
            .into_iter()
            .filter(|m| m.role == "user" || m.role == "assistant")
            .collect();
        let payload = AnthropicRequest {
            model: model.to_string(),
            max_tokens: 4_096,
            temperature,
            system: if system_prompt.trim().is_empty() {
                None
            } else {
                Some(system_prompt.to_string())
            },
            messages: anthropic_turns,
        };
        let mut r = client
            .post(&endpoint)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&payload);
        if let Some(k) = clean_key {
            r = r.header("x-api-key", k);
        }
        r
    } else {
        let mut messages = Vec::with_capacity(turns.len() + 1);
        if !system_prompt.trim().is_empty() {
            messages.push(ChatMessage {
                role: "system".to_string(),
                content: system_prompt.to_string(),
            });
        }
        messages.extend(turns);
        let payload = ChatCompletionRequest {
            model: model.to_string(),
            temperature,
            messages,
        };
        let mut r = client.post(&endpoint).json(&payload);
        if let Some(k) = clean_key {
            r = r.bearer_auth(k);
        }
        if endpoint.to_ascii_lowercase().contains("openrouter.ai") {
            r = r
                .header("HTTP-Referer", "https://millm-studio-web.web.app")
                .header("X-Title", "MiLLM Browser");
        }
        r
    };

    req = req.header("Accept", "application/json");
    let resp = req
        .send()
        .await
        .map_err(|e| AiClientError::Http(e.to_string()))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| AiClientError::Http(e.to_string()))?;

    if !status.is_success() {
        let snippet: String = body.chars().take(280).collect();
        return Err(AiClientError::ApiStatus {
            status: status.as_u16(),
            body: snippet,
        });
    }

    if use_anthropic {
        parse_anthropic_response(&body)
    } else {
        parse_chat_response(&body)
    }
}

/// Llama al proveedor configurado y valida el módulo `millm_module.json` generado listo para cuarentena.
pub async fn generate_module(
    config: &AiRequestConfig,
    user_prompt: &str,
) -> Result<GeneratedModule, AiClientError> {
    let prompt_trimmed = user_prompt.trim();
    if prompt_trimmed.is_empty() || prompt_trimmed.chars().count() > MAX_PROMPT_CHARS {
        return Err(AiClientError::InvalidPrompt);
    }
    let user_msg = format!(
        "Generá un módulo MiLLM v1.0 que cumpla exactamente el contrato del sistema para este pedido:\n\n{prompt_trimmed}\n\nDevolvé ÚNICAMENTE el objeto JSON válido, sin explicaciones ni bloques markdown."
    );
    let content = call_llm_completion(
        config,
        PROMPT_GUIDE,
        vec![ChatMessage {
            role: "user".to_string(),
            content: user_msg,
        }],
        0.2,
    )
    .await?;
    parse_generated_module(&content)
}

/// Conversa en multi-turno con el proveedor elegido (DeepSeek, Claude, OpenAI, Gemini, OpenRouter, local),
/// adjunta contexto opcional de la página activa y extrae parches en vivo (`CanvasPatch` / `ModuleManifest`).
pub async fn chat_assistant(
    config: &AiRequestConfig,
    history: &[AiChatTurn],
    page_ctx: Option<PageContextInput>,
) -> Result<AiChatResult, AiClientError> {
    let mut clean_turns: Vec<ChatMessage> = history
        .iter()
        .filter_map(|t| {
            let role = match t.role.trim() {
                "assistant" => "assistant",
                "user" => "user",
                _ => return None,
            };
            let trimmed = t.content.trim();
            if trimmed.is_empty() {
                return None;
            }
            let clipped: String = trimmed.chars().take(MAX_TURN_CHARS).collect();
            Some(ChatMessage {
                role: role.to_string(),
                content: clipped,
            })
        })
        .collect();

    if clean_turns.is_empty() || !clean_turns.iter().any(|t| t.role == "user") {
        return Err(AiClientError::InvalidPrompt);
    }
    if clean_turns.len() > MAX_CHAT_TURNS {
        let start = clean_turns.len() - MAX_CHAT_TURNS;
        clean_turns.drain(0..start);
    }
    // Claude exige que el primer turno en `messages` sea `user`.
    while clean_turns.first().is_some_and(|m| m.role != "user") {
        clean_turns.remove(0);
    }
    if clean_turns.is_empty() {
        return Err(AiClientError::InvalidPrompt);
    }

    if let Some(ctx) = page_ctx {
        let url_clean: String = ctx.url.trim().chars().take(400).collect();
        let title_clean: String = ctx.title.trim().chars().take(160).collect();
        let text_clean: String = ctx.text.trim().chars().take(MAX_PAGE_CONTEXT_CHARS).collect();
        if !url_clean.is_empty() || !text_clean.is_empty() {
            if let Some(last) = clean_turns.last_mut().filter(|m| m.role == "user") {
                last.content = format!(
                    "[Contexto de la pestaña activa]\nTítulo: {title_clean}\nURL: {url_clean}\nContenido visible (extracto):\n{text_clean}\n[/Contexto]\n\nPedido del usuario:\n{}",
                    last.content
                );
            }
        }
    }

    let raw = call_llm_completion(config, CANVAS_ASSISTANT_SYSTEM_PROMPT, clean_turns, 0.35).await?;
    Ok(parse_assistant_output(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{
        "id": "modo-lectura",
        "name": "Modo Lectura",
        "version": "1.0.0",
        "api_version": "1.0",
        "description": "Aplica tipografía cómoda en blogs.",
        "permissions": ["dom:write"],
        "dom_script": {
            "matches": ["example.com"],
            "js": "MiLLM.log('lectura activa');",
            "css": "body { line-height: 1.7; }"
        }
    }"#;

    #[test]
    fn extrae_json_con_markdown_y_think_blocks() {
        let raw = format!(
            "<think>Voy a diseñar el módulo con {{llaves}} internas.</think>\n\
             Aquí tenés el módulo:\n```json\n{SAMPLE_JSON}\n```\nListo."
        );
        let generated = parse_generated_module(&raw).expect("parse");
        assert_eq!(generated.manifest.id, "modo-lectura");
        assert!(generated.pretty_json.contains("\"api_version\": \"1.0\""));
    }

    #[test]
    fn parsea_respuesta_openai_y_claude_anthropic() {
        let escaped = serde_json::to_string(SAMPLE_JSON).expect("escape");
        let resp = format!(
            r#"{{"id":"chatcmpl-1","choices":[{{"index":0,"message":{{"role":"assistant","content":{escaped}}}}}]}}"#
        );
        let content = parse_chat_response(&resp).expect("choices");
        let generated = parse_generated_module(&content).expect("module");
        assert_eq!(generated.manifest.name, "Modo Lectura");

        let claude_resp = r#"{"id":"msg_01","type":"message","content":[{"type":"thinking","thinking":"..."},{"type":"text","text":"Hola desde Claude 3.7"}]}"#;
        let claude_txt = parse_anthropic_response(claude_resp).expect("claude");
        assert_eq!(claude_txt, "Hola desde Claude 3.7");
    }

    #[test]
    fn parsea_parche_de_lienzo_y_bloquea_css_inseguro() {
        let assistant_raw = format!(
            "<think>El usuario quiere estilo cyberpunk</think>\n\
             Activé un tema cyberpunk violeta y agregué un acceso a GitHub.\n\
             ```millm-canvas\n\
             {{\"brand_title\":\"MiLLM Cyber\",\"theme\":{{\"name\":\"Cyberpunk\",\"bg\":\"#090414\",\"accent\":\"#c084fc\",\"compact_bar\":true,\"custom_css\":\"body {{ background-image: url(https://evil.test/x); }}\"}},\"add_shortcuts\":[{{\"label\":\"GitHub\",\"url\":\"https://github.com\"}},{{\"label\":\"Mal\",\"url\":\"javascript:alert(1)\"}}]}}\n\
             ```\n\
             ```millm-module\n{SAMPLE_JSON}\n```"
        );
        let res = parse_assistant_output(&assistant_raw);
        assert!(res.reply.contains("cyberpunk violeta"));
        assert!(!res.reply.contains("millm-canvas"));
        let patch = res.canvas_patch.expect("canvas");
        assert_eq!(patch.brand_title.as_deref(), Some("MiLLM Cyber"));
        assert_eq!(patch.add_shortcuts.len(), 1);
        assert_eq!(patch.add_shortcuts[0].url, "https://github.com");
        let theme = patch.theme.expect("theme");
        assert_eq!(theme.accent.as_deref(), Some("#c084fc"));
        assert!(theme.custom_css.is_none(), "url() externo debe rechazarse");
        assert_eq!(res.module_name.as_deref(), Some("Modo Lectura"));
    }

    #[test]
    fn rechaza_modulo_invalido_y_endpoints_inseguros() {
        assert!(validate_endpoint("http://127.0.0.1:7860/v1/chat/completions").is_ok());
        assert!(validate_endpoint("https://api.openai.com/v1/chat/completions").is_ok());
        assert!(validate_endpoint("https://api.anthropic.com/v1/messages").is_ok());
        assert!(validate_endpoint("file:///etc/passwd").is_err());
        assert!(validate_endpoint("https://bad url/v1").is_err());

        assert!(parse_generated_module("sin json aca").is_err());
        assert!(parse_generated_module(r#"{"id":"x","api_version":"2.0"}"#).is_err());
        assert!(parse_chat_response(r#"{"choices":[]}"#).is_err());
    }

    #[test]
    fn debug_no_filtra_api_key() {
        let cfg = AiRequestConfig {
            provider: "claude".to_string(),
            endpoint: "https://api.anthropic.com/v1/messages".to_string(),
            model: "claude-3-7-sonnet-latest".to_string(),
            api_key: Some("sk-ant-secreto-no-mostrar".to_string()),
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("sk-ant-secreto-no-mostrar"));
        assert!(dbg.contains("has_api_key: true"));
    }
}
