//! Cliente universal de IA compatible con `/v1/chat/completions` (Fase 4).

pub mod openai_compat;

pub use openai_compat::{generate_module, AiRequestConfig, GeneratedModule};
