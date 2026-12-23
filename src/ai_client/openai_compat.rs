//! Cliente universal `/v1/chat/completions` (Fase 4).
//!
//! Soporta cualquier servidor compatible con OpenAI Chat Completions:
//! OpenAI, Gemini (endpoint OpenAI), DeepSeek, OpenRouter, Ollama, llama.cpp
//! y MiLLM Studio local (`http://127.0.0.1:7860/v1/chat/completions`).
//!
//! La salida del modelo siempre se extrae, limpia (bloques `<think>`, fences
//! markdown) y se valida contra `millm_module.json` v1.0 antes de entrar en
//! cuarentena `Trial`.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

use crate::modules::manifest::{self, ModuleManifest};
use crate::modules::prompt_guide::PROMPT_GUIDE;

const HTTP_TIMEOUT_SECS: u64 = 90;
const MAX_PROMPT_CHARS: usize = 4_000;

#[derive(Debug, Error)]
pub enum AiClientError {
    #[error("endpoint inválido: usá una URL http:// o https:// válida")]
    InvalidEndpoint,
    #[error("el modelo no puede estar vacío")]
    InvalidModel,
    #[error("el pedido de módulo está vacío o supera los {MAX_PROMPT_CHARS} caracteres")]
    InvalidPrompt,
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

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: &'static str,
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

fn build_request(model: &str, user_prompt: &str) -> ChatCompletionRequest {
    let user_msg = format!(
        "Generá un módulo MiLLM v1.0 que cumpla exactamente el contrato del sistema para este pedido:\n\n{}\n\nDevolvé ÚNICAMENTE el objeto JSON válido, sin explicaciones ni bloques markdown.",
        user_prompt.trim()
    );
    ChatCompletionRequest {
        model: model.trim().to_string(),
        temperature: 0.2,
        messages: vec![
            ChatMessage {
                role: "system",
                content: PROMPT_GUIDE.to_string(),
            },
            ChatMessage {
                role: "user",
                content: user_msg,
            },
        ],
    }
}

/// Elimina bloques `<think>...</think>` emitidos por modelos razonadores (DeepSeek/MiLLM R1).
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
            // Bloque <think> sin cerrar: descartar hasta el primer '{' si existe.
            if let Some(brace) = out[start..].find('{') {
                out.replace_range(start..start + brace, "");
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
    let candidate = find_balanced_json_object(trimmed)
        .ok_or_else(|| AiClientError::InvalidModuleJson("no se encontró un objeto JSON `{...}`".to_string()))?;
    let manifest = manifest::parse_and_validate(candidate)
        .map_err(AiClientError::InvalidModuleJson)?;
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

/// Llama al endpoint `/v1/chat/completions` y valida el módulo generado listo para cuarentena.
pub async fn generate_module(
    config: &AiRequestConfig,
    user_prompt: &str,
) -> Result<GeneratedModule, AiClientError> {
    let endpoint = validate_endpoint(&config.endpoint)?;
    if config.model.trim().is_empty() {
        return Err(AiClientError::InvalidModel);
    }
    let prompt_trimmed = user_prompt.trim();
    if prompt_trimmed.is_empty() || prompt_trimmed.chars().count() > MAX_PROMPT_CHARS {
        return Err(AiClientError::InvalidPrompt);
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .user_agent(concat!("MiLLM-Browser/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| AiClientError::Http(e.to_string()))?;

    let payload = build_request(&config.model, prompt_trimmed);
    let mut req = client.post(&endpoint).json(&payload);
    if let Some(key) = &config.api_key {
        let trimmed_key = key.trim();
        if !trimmed_key.is_empty() {
            req = req.bearer_auth(trimmed_key);
        }
    }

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

    let content = parse_chat_response(&body)?;
    parse_generated_module(&content)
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
    fn parsea_respuesta_openai_compat() {
        let escaped = serde_json::to_string(SAMPLE_JSON).expect("escape");
        let resp = format!(
            r#"{{"id":"chatcmpl-1","choices":[{{"index":0,"message":{{"role":"assistant","content":{escaped}}}}}]}}"#
        );
        let content = parse_chat_response(&resp).expect("choices");
        let generated = parse_generated_module(&content).expect("module");
        assert_eq!(generated.manifest.name, "Modo Lectura");
    }

    #[test]
    fn rechaza_modulo_invalido_y_endpoints_inseguros() {
        assert!(validate_endpoint("http://127.0.0.1:7860/v1/chat/completions").is_ok());
        assert!(validate_endpoint("https://api.openai.com/v1/chat/completions").is_ok());
        assert!(validate_endpoint("file:///etc/passwd").is_err());
        assert!(validate_endpoint("https://bad url/v1").is_err());

        assert!(parse_generated_module("sin json aca").is_err());
        assert!(parse_generated_module(r#"{"id":"x","api_version":"2.0"}"#).is_err());
        assert!(parse_chat_response(r#"{"choices":[]}"#).is_err());
    }

    #[test]
    fn debug_no_filtra_api_key() {
        let cfg = AiRequestConfig {
            endpoint: "https://api.deepseek.com/v1/chat/completions".to_string(),
            model: "deepseek-chat".to_string(),
            api_key: Some("sk-secreto-no-mostrar".to_string()),
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("sk-secreto-no-mostrar"));
        assert!(dbg.contains("has_api_key: true"));
    }
}
