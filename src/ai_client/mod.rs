//! Cliente universal multi-proveedor de IA:
//! - Compatible con OpenAI `/v1/chat/completions` (DeepSeek, OpenAI, Gemini, OpenRouter, Groq, Mistral, xAI, MiLLM Studio, Ollama, llama.cpp).
//! - Compatible nativamente con Claude Anthropic `/v1/messages` (`x-api-key` + `anthropic-version`).
//! - Soporta generación de módulos `millm_module.json` y chat conversacional + personalización en vivo (`CanvasPatch`).

pub mod openai_compat;

pub use openai_compat::{
    chat_assistant, generate_module, sanitize_canvas_patch, AiChatResult, AiChatTurn,
    AiRequestConfig, CanvasPatch, GeneratedModule, PageContextInput,
};
