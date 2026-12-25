//! Bóveda local cifrada (Fase 4) para perfiles de IA y API keys.
//!
//! Reglas de seguridad:
//! - Las API keys se persisten exclusivamente cifradas con AES-256-GCM + Argon2id
//!   en `<data_dir>/vault.millm.enc`.
//! - Nunca se loguean ni se devuelven en texto plano a la UI del Chrome
//!   (`VaultEntryView` solo expone metadatos y últimos 4 caracteres opcionales).
//! - Al bloquear la bóveda (`lock`) o al cerrarla (`Drop`), las claves en RAM se
//!   limpian con `zeroize`.

pub mod crypto;

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

use crate::vault::crypto::{decrypt_with_passphrase, encrypt_with_passphrase, CryptoError, EncryptedEnvelope};

pub const VAULT_FILE: &str = "vault.millm.enc";
const VAULT_AAD: &[u8] = b"millm-browser-vault-v1";

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("la bóveda está bloqueada; desbloqueala primero con tu frase maestra")]
    Locked,
    #[error("identificador de perfil inválido (usá 1 a 48 caracteres alfanuméricos, '-', '_' o '.')")]
    InvalidProfileId,
    #[error("endpoint inválido: debe comenzar con http:// o https://")]
    InvalidEndpoint,
    #[error("el nombre del modelo no puede estar vacío")]
    InvalidModel,
    #[error("no existe el perfil «{0}» en la bóveda")]
    NotFound(String),
    #[error("error criptográfico: {0}")]
    Crypto(#[from] CryptoError),
    #[error("error de disco al guardar/leer la bóveda: {0}")]
    Io(String),
    #[error("formato interno de bóveda corrupto")]
    CorruptPayload,
}

#[derive(Clone, Serialize, Deserialize)]
struct VaultSecret {
    provider: String,
    endpoint: String,
    model: String,
    api_key: String,
}

impl Drop for VaultSecret {
    fn drop(&mut self) {
        self.api_key.zeroize();
    }
}

impl fmt::Debug for VaultSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultSecret")
            .field("provider", &self.provider)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &"[REDACTED]")
            .finish()
    }
}

#[derive(Serialize, Deserialize, Default)]
struct VaultPayload {
    entries: BTreeMap<String, VaultSecret>,
}

/// Vista segura de un perfil de IA para la UI (jamás incluye la API key).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultEntryView {
    pub id: String,
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub has_key: bool,
    pub key_hint: String,
}

/// Estado público de la bóveda para la UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultStatusView {
    pub exists: bool,
    pub unlocked: bool,
    pub entries: Vec<VaultEntryView>,
}

/// Credenciales internas resueltas solo en memoria Rust para `ai_client`.
pub struct ResolvedAiProfile {
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
}

impl Drop for ResolvedAiProfile {
    fn drop(&mut self) {
        if let Some(key) = &mut self.api_key {
            key.zeroize();
        }
    }
}

impl fmt::Debug for ResolvedAiProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedAiProfile")
            .field("provider", &self.provider)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

struct UnlockedState {
    passphrase: String,
    entries: BTreeMap<String, VaultSecret>,
}

impl Drop for UnlockedState {
    fn drop(&mut self) {
        self.passphrase.zeroize();
        self.entries.clear();
    }
}

pub struct Vault {
    data_dir: PathBuf,
    unlocked: Option<UnlockedState>,
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.lock();
    }
}

fn mask_hint(key: &str) -> String {
    let trimmed = key.trim();
    let count = trimmed.chars().count();
    if count == 0 {
        return String::new();
    }
    if count <= 4 {
        return "••••".to_string();
    }
    let tail: String = trimmed.chars().skip(count - 4).collect();
    format!("••••{tail}")
}

fn valid_profile_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 48
        && bytes.iter().all(|b| {
            b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.'
        })
}

fn valid_endpoint(url: &str) -> bool {
    let u = url.trim();
    if u.len() <= 10 || u.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((scheme, rest)) = u.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return false;
    }
    let lower_auth = authority.to_ascii_lowercase();
    let host = if lower_auth.starts_with('[') {
        let Some(end) = lower_auth.find(']') else {
            return false;
        };
        let after = &lower_auth[end + 1..];
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return false;
            };
            if port.is_empty() || port.parse::<u16>().is_err() {
                return false;
            }
        }
        &lower_auth[..=end]
    } else if let Some((h, port)) = lower_auth.split_once(':') {
        if port.is_empty() || port.parse::<u16>().is_err() {
            return false;
        }
        h
    } else {
        &lower_auth
    };
    if host.is_empty() {
        return false;
    }
    if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        matches!(host, "localhost" | "127.0.0.1" | "[::1]")
    } else {
        false
    }
}

impl Vault {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            unlocked: None,
        }
    }

    pub fn file_path(&self) -> PathBuf {
        self.data_dir.join(VAULT_FILE)
    }

    pub fn exists(&self) -> bool {
        self.file_path().exists()
    }

    pub fn status_view(&self) -> VaultStatusView {
        let entries = match &self.unlocked {
            Some(st) => st
                .entries
                .iter()
                .map(|(id, secret)| VaultEntryView {
                    id: id.clone(),
                    provider: secret.provider.clone(),
                    endpoint: secret.endpoint.clone(),
                    model: secret.model.clone(),
                    has_key: !secret.api_key.trim().is_empty(),
                    key_hint: mask_hint(&secret.api_key),
                })
                .collect(),
            None => Vec::new(),
        };
        VaultStatusView {
            exists: self.exists(),
            unlocked: self.unlocked.is_some(),
            entries,
        }
    }

    /// Si existe el archivo, descifra y desbloquea la bóveda; si no existe, la crea vacía.
    pub fn unlock_or_create(&mut self, passphrase: &str) -> Result<VaultStatusView, VaultError> {
        let path = self.file_path();
        if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|e| VaultError::Io(e.to_string()))?;
            let env: EncryptedEnvelope =
                serde_json::from_str(&raw).map_err(|_| VaultError::CorruptPayload)?;
            let mut plain = decrypt_with_passphrase(passphrase, &env, VAULT_AAD)?;
            let parsed = serde_json::from_slice::<VaultPayload>(&plain);
            plain.zeroize();
            let payload = parsed.map_err(|_| VaultError::CorruptPayload)?;
            self.unlocked = Some(UnlockedState {
                passphrase: passphrase.to_string(),
                entries: payload.entries,
            });
            Ok(self.status_view())
        } else {
            let state = UnlockedState {
                passphrase: passphrase.to_string(),
                entries: BTreeMap::new(),
            };
            self.unlocked = Some(state);
            if let Err(err) = self.persist() {
                self.lock();
                return Err(err);
            }
            Ok(self.status_view())
        }
    }

    /// Bloquea la bóveda y limpia inmediatamente las claves de la RAM.
    pub fn lock(&mut self) {
        self.unlocked = None;
    }

    /// Guarda o actualiza un perfil de IA. Si `api_key` es `None` y el perfil ya
    /// existía, conserva la API key cifrada anterior.
    pub fn upsert_profile(
        &mut self,
        id: &str,
        provider: &str,
        endpoint: &str,
        model: &str,
        api_key: Option<&str>,
    ) -> Result<VaultStatusView, VaultError> {
        let id = id.trim();
        let endpoint = endpoint.trim();
        let model = model.trim();
        let provider = if provider.trim().is_empty() {
            "custom"
        } else {
            provider.trim()
        };

        if !valid_profile_id(id) {
            return Err(VaultError::InvalidProfileId);
        }
        if !valid_endpoint(endpoint) {
            return Err(VaultError::InvalidEndpoint);
        }
        if model.is_empty() || model.chars().count() > 120 {
            return Err(VaultError::InvalidModel);
        }

        let st = self.unlocked.as_mut().ok_or(VaultError::Locked)?;
        let resolved_key = match api_key {
            Some(k) => k.trim().to_string(),
            None => st
                .entries
                .get(id)
                .map(|existing| existing.api_key.clone())
                .unwrap_or_default(),
        };

        let mut next_entries = st.entries.clone();
        next_entries.insert(
            id.to_string(),
            VaultSecret {
                provider: provider.to_string(),
                endpoint: endpoint.to_string(),
                model: model.to_string(),
                api_key: resolved_key,
            },
        );
        Self::persist_entries_to(&self.data_dir, &st.passphrase, &next_entries)?;
        st.entries = next_entries;
        Ok(self.status_view())
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<VaultStatusView, VaultError> {
        let st = self.unlocked.as_mut().ok_or(VaultError::Locked)?;
        if !st.entries.contains_key(id) {
            return Err(VaultError::NotFound(id.to_string()));
        }
        let mut next_entries = st.entries.clone();
        next_entries.remove(id);
        Self::persist_entries_to(&self.data_dir, &st.passphrase, &next_entries)?;
        st.entries = next_entries;
        Ok(self.status_view())
    }

    /// Resuelve credenciales para el cliente IA interno (jamás sale a la UI).
    pub fn resolve_profile(&self, id: &str) -> Result<ResolvedAiProfile, VaultError> {
        let st = self.unlocked.as_ref().ok_or(VaultError::Locked)?;
        let entry = st
            .entries
            .get(id)
            .ok_or_else(|| VaultError::NotFound(id.to_string()))?;
        let key = if entry.api_key.trim().is_empty() {
            None
        } else {
            Some(entry.api_key.clone())
        };
        Ok(ResolvedAiProfile {
            provider: entry.provider.clone(),
            endpoint: entry.endpoint.clone(),
            model: entry.model.clone(),
            api_key: key,
        })
    }

    fn persist(&self) -> Result<(), VaultError> {
        let st = self.unlocked.as_ref().ok_or(VaultError::Locked)?;
        Self::persist_entries_to(&self.data_dir, &st.passphrase, &st.entries)
    }

    fn persist_entries_to(
        data_dir: &Path,
        passphrase: &str,
        entries: &BTreeMap<String, VaultSecret>,
    ) -> Result<(), VaultError> {
        let payload = VaultPayload {
            entries: entries.clone(),
        };
        let mut raw = serde_json::to_vec(&payload).map_err(|_| VaultError::CorruptPayload)?;
        let envelope = encrypt_with_passphrase(passphrase, &raw, VAULT_AAD);
        raw.zeroize();
        let envelope = envelope?;
        let json = serde_json::to_string_pretty(&envelope).map_err(|_| VaultError::CorruptPayload)?;
        fs::create_dir_all(data_dir).map_err(|e| VaultError::Io(e.to_string()))?;
        let path = data_dir.join(VAULT_FILE);
        let tmp_path = data_dir.join(format!("{VAULT_FILE}.tmp"));
        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(VaultError::Io(e.to_string()));
        }
        if let Err(e) = fs::rename(&tmp_path, &path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(VaultError::Io(e.to_string()));
        }
        Ok(())
    }
}

// ============================================================================
// Gestor rápido multi-proveedor (cifrado AES-256-GCM con llave local de equipo)
// Permite guardar API Keys independientes para DeepSeek, Claude, OpenAI,
// Gemini, OpenRouter, Groq, Mistral, xAI y motores locales sin requerir frase
// maestra manual en cada arranque, manteniendo cifrado en disco y zeroize.
// ============================================================================

pub const QUICK_AI_FILE: &str = "quick_ai.millm.enc";
const QUICK_AI_KEY_FILE: &str = ".millm_device.key";
const QUICK_AI_AAD: &[u8] = b"millm-browser-quick-ai-v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuickProviderView {
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub has_key: bool,
    pub key_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuickAiStatusView {
    pub active_provider: String,
    pub providers: Vec<QuickProviderView>,
}

#[derive(Serialize, Deserialize, Default)]
struct QuickAiDiskPayload {
    #[serde(default)]
    active_provider: String,
    #[serde(default)]
    entries: BTreeMap<String, VaultSecret>,
}

pub struct QuickAiStore {
    data_dir: PathBuf,
    active_provider: String,
    entries: BTreeMap<String, VaultSecret>,
}

impl Drop for QuickAiStore {
    fn drop(&mut self) {
        self.entries.clear();
    }
}

/// Presets por defecto para todos los proveedores soportados en 1 clic.
pub fn default_provider_preset(provider: &str) -> (&'static str, &'static str, &'static str) {
    match provider.trim().to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => (
            "claude",
            "https://api.anthropic.com/v1/messages",
            "claude-3-7-sonnet-latest",
        ),
        "openai" => (
            "openai",
            "https://api.openai.com/v1/chat/completions",
            "gpt-4o-mini",
        ),
        "gemini" | "google" => (
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini-2.5-flash",
        ),
        "openrouter" => (
            "openrouter",
            "https://openrouter.ai/api/v1/chat/completions",
            "openrouter/auto",
        ),
        "groq" => (
            "groq",
            "https://api.groq.com/openai/v1/chat/completions",
            "llama-3.3-70b-versatile",
        ),
        "mistral" => (
            "mistral",
            "https://api.mistral.ai/v1/chat/completions",
            "mistral-small-latest",
        ),
        "xai" | "grok" => (
            "xai",
            "https://api.x.ai/v1/chat/completions",
            "grok-2-latest",
        ),
        "millm-studio" | "millm" => (
            "millm-studio",
            "http://127.0.0.1:7860/v1/chat/completions",
            "millm-local",
        ),
        "ollama" => (
            "ollama",
            "http://127.0.0.1:11434/v1/chat/completions",
            "qwen2.5-coder:7b",
        ),
        "llamacpp" | "llama.cpp" => (
            "llamacpp",
            "http://127.0.0.1:8080/v1/chat/completions",
            "local-model",
        ),
        "custom" => (
            "custom",
            "https://api.openai.com/v1/chat/completions",
            "gpt-4o-mini",
        ),
        _ => (
            "deepseek",
            "https://api.deepseek.com/v1/chat/completions",
            "deepseek-chat",
        ),
    }
}

const KNOWN_QUICK_PROVIDERS: &[&str] = &[
    "deepseek",
    "claude",
    "openai",
    "gemini",
    "openrouter",
    "groq",
    "mistral",
    "xai",
    "millm-studio",
    "ollama",
    "llamacpp",
    "custom",
];

impl QuickAiStore {
    pub fn load(data_dir: PathBuf) -> Self {
        let mut store = Self {
            data_dir,
            active_provider: "deepseek".to_string(),
            entries: BTreeMap::new(),
        };
        store.reload_quiet();
        store
    }

    fn device_passphrase(&self) -> Result<String, VaultError> {
        fs::create_dir_all(&self.data_dir).map_err(|e| VaultError::Io(e.to_string()))?;
        let key_path = self.data_dir.join(QUICK_AI_KEY_FILE);
        if key_path.exists() {
            let existing = fs::read_to_string(&key_path)
                .map_err(|e| VaultError::Io(e.to_string()))?
                .trim()
                .to_string();
            if existing.len() >= 32 {
                return Ok(existing);
            }
        }
        let generated = crate::vault::crypto::random_token_hex(32);
        let tmp = self.data_dir.join(format!("{QUICK_AI_KEY_FILE}.tmp"));
        fs::write(&tmp, &generated).map_err(|e| VaultError::Io(e.to_string()))?;
        fs::rename(&tmp, &key_path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            VaultError::Io(e.to_string())
        })?;
        Ok(generated)
    }

    fn reload_quiet(&mut self) {
        let enc_path = self.data_dir.join(QUICK_AI_FILE);
        if !enc_path.exists() {
            return;
        }
        let Ok(mut pass) = self.device_passphrase() else {
            return;
        };
        let Ok(raw) = fs::read_to_string(&enc_path) else {
            pass.zeroize();
            return;
        };
        let Ok(env) = serde_json::from_str::<EncryptedEnvelope>(&raw) else {
            pass.zeroize();
            return;
        };
        // Usamos parámetros ágiles para el almacén rápido local.
        if let Ok(mut plain) = decrypt_with_passphrase(&pass, &env, QUICK_AI_AAD) {
            if let Ok(parsed) = serde_json::from_slice::<QuickAiDiskPayload>(&plain) {
                if !parsed.active_provider.trim().is_empty() {
                    self.active_provider = parsed.active_provider;
                }
                self.entries = parsed.entries;
            }
            plain.zeroize();
        }
        pass.zeroize();
    }

    fn persist(&self) -> Result<(), VaultError> {
        let mut pass = self.device_passphrase()?;
        let payload = QuickAiDiskPayload {
            active_provider: self.active_provider.clone(),
            entries: self.entries.clone(),
        };
        let mut raw = serde_json::to_vec(&payload).map_err(|_| VaultError::CorruptPayload)?;
        // m_cost = 4096 KiB (4 MiB), t_cost = 1: instantáneo (<15 ms) en Celeron 2 núcleos
        // manteniendo AES-256-GCM autenticado con llave aleatoria de 256 bits.
        let env_res =
            crate::vault::crypto::encrypt_with_params(&pass, &raw, QUICK_AI_AAD, 4_096, 1, 1);
        raw.zeroize();
        pass.zeroize();
        let envelope = env_res?;
        let json =
            serde_json::to_string_pretty(&envelope).map_err(|_| VaultError::CorruptPayload)?;
        let path = self.data_dir.join(QUICK_AI_FILE);
        let tmp = self.data_dir.join(format!("{QUICK_AI_FILE}.tmp"));
        let write_res = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(VaultError::Io(e.to_string()));
        }
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(VaultError::Io(e.to_string()));
        }
        Ok(())
    }

    pub fn status_view(&self) -> QuickAiStatusView {
        let mut providers = Vec::with_capacity(KNOWN_QUICK_PROVIDERS.len());
        for &known in KNOWN_QUICK_PROVIDERS {
            if let Some(saved) = self.entries.get(known) {
                providers.push(QuickProviderView {
                    provider: known.to_string(),
                    endpoint: saved.endpoint.clone(),
                    model: saved.model.clone(),
                    has_key: !saved.api_key.trim().is_empty(),
                    key_hint: mask_hint(&saved.api_key),
                });
            } else {
                let (norm, ep, model) = default_provider_preset(known);
                providers.push(QuickProviderView {
                    provider: norm.to_string(),
                    endpoint: ep.to_string(),
                    model: model.to_string(),
                    has_key: false,
                    key_hint: String::new(),
                });
            }
        }
        for (id, saved) in &self.entries {
            if !KNOWN_QUICK_PROVIDERS.contains(&id.as_str()) {
                providers.push(QuickProviderView {
                    provider: id.clone(),
                    endpoint: saved.endpoint.clone(),
                    model: saved.model.clone(),
                    has_key: !saved.api_key.trim().is_empty(),
                    key_hint: mask_hint(&saved.api_key),
                });
            }
        }
        QuickAiStatusView {
            active_provider: self.active_provider.clone(),
            providers,
        }
    }

    /// Guarda o actualiza un proveedor (ej. `deepseek`, `claude`, `openai`, `gemini`, `openrouter`)
    /// y lo marca como activo. Si `api_key` es `None` o vacía, conserva la API key previa de ese proveedor.
    pub fn save_provider(
        &mut self,
        provider: &str,
        endpoint: Option<&str>,
        model: Option<&str>,
        api_key: Option<&str>,
    ) -> Result<QuickAiStatusView, VaultError> {
        let raw_prov = provider.trim().to_ascii_lowercase();
        let (preset_id, preset_ep, preset_model) = default_provider_preset(&raw_prov);
        let id = if valid_profile_id(&raw_prov) && raw_prov != "anthropic" && raw_prov != "google" && raw_prov != "grok" {
            raw_prov
        } else {
            preset_id.to_string()
        };

        let existing = self.entries.get(&id);
        let resolved_ep = endpoint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| existing.map(|e| e.endpoint.as_str()))
            .unwrap_or(preset_ep)
            .to_string();
        let resolved_model = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| existing.map(|e| e.model.as_str()))
            .unwrap_or(preset_model)
            .to_string();

        if !valid_endpoint(&resolved_ep) {
            return Err(VaultError::InvalidEndpoint);
        }
        if resolved_model.is_empty() || resolved_model.chars().count() > 120 {
            return Err(VaultError::InvalidModel);
        }

        let resolved_key = match api_key.map(str::trim) {
            Some(k) if !k.is_empty() => k.to_string(),
            _ => existing.map(|e| e.api_key.clone()).unwrap_or_default(),
        };

        self.entries.insert(
            id.clone(),
            VaultSecret {
                provider: id.clone(),
                endpoint: resolved_ep,
                model: resolved_model,
                api_key: resolved_key,
            },
        );
        self.active_provider = id;
        self.persist()?;
        Ok(self.status_view())
    }

    /// Cambia el proveedor activo sin alterar claves guardadas.
    pub fn set_active(&mut self, provider: &str) -> Result<QuickAiStatusView, VaultError> {
        let raw = provider.trim().to_ascii_lowercase();
        if !valid_profile_id(&raw) {
            return Err(VaultError::InvalidProfileId);
        }
        self.active_provider = raw;
        self.persist()?;
        Ok(self.status_view())
    }

    /// Borra únicamente la API key del proveedor indicado.
    pub fn clear_provider_key(&mut self, provider: &str) -> Result<QuickAiStatusView, VaultError> {
        let raw = provider.trim().to_ascii_lowercase();
        if let Some(entry) = self.entries.get_mut(&raw) {
            entry.api_key.zeroize();
            entry.api_key.clear();
        }
        self.persist()?;
        Ok(self.status_view())
    }

    /// Resuelve credenciales en memoria para el proveedor pedido (o el activo si es `None`).
    pub fn resolve(&self, provider: Option<&str>) -> ResolvedAiProfile {
        let target = provider
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.active_provider)
            .to_ascii_lowercase();
        if let Some(saved) = self.entries.get(&target) {
            let key = if saved.api_key.trim().is_empty() {
                None
            } else {
                Some(saved.api_key.clone())
            };
            return ResolvedAiProfile {
                provider: saved.provider.clone(),
                endpoint: saved.endpoint.clone(),
                model: saved.model.clone(),
                api_key: key,
            };
        }
        let (norm, ep, model) = default_provider_preset(&target);
        ResolvedAiProfile {
            provider: norm.to_string(),
            endpoint: ep.to_string(),
            model: model.to_string(),
            api_key: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "millm-vault-test-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn boveda_crea_guarda_bloquea_y_reabre_sin_exponer_llave() {
        let dir = temp_dir("lifecycle");
        let mut vault = Vault::new(dir.clone());
        assert!(!vault.exists());
        assert!(!vault.status_view().unlocked);

        let st = vault.unlock_or_create("mi-clave-maestra").expect("create");
        assert!(st.exists);
        assert!(st.unlocked);

        let st = vault
            .upsert_profile(
                "deepseek",
                "deepseek",
                "https://api.deepseek.com/v1/chat/completions",
                "deepseek-chat",
                Some("sk-super-secreto-9876"),
            )
            .expect("upsert");
        assert_eq!(st.entries.len(), 1);
        assert!(st.entries[0].has_key);
        assert_eq!(st.entries[0].key_hint, "••••9876");
        let serialized_view = serde_json::to_string(&st).expect("json");
        assert!(!serialized_view.contains("sk-super-secreto"));

        // El archivo en disco está cifrado (no contiene la key ni el modelo en claro).
        let on_disk = fs::read_to_string(vault.file_path()).expect("read");
        assert!(!on_disk.contains("sk-super-secreto"));
        assert!(!on_disk.contains("deepseek-chat"));

        // Bloquear limpia estado en memoria.
        vault.lock();
        assert!(!vault.status_view().unlocked);
        assert!(vault.resolve_profile("deepseek").is_err());

        // Clave incorrecta rechazada.
        assert!(vault.unlock_or_create("clave-equivocada").is_err());

        // Clave correcta recupera la credencial internamente.
        let st2 = vault.unlock_or_create("mi-clave-maestra").expect("reopen");
        assert_eq!(st2.entries.len(), 1);
        let cred = vault.resolve_profile("deepseek").expect("resolve");
        assert_eq!(cred.api_key.as_deref(), Some("sk-super-secreto-9876"));
        assert!(!format!("{cred:?}").contains("sk-super-secreto"));

        // Actualizar sin pasar key preserva la existente.
        vault
            .upsert_profile(
                "deepseek",
                "deepseek",
                "https://api.deepseek.com/v1/chat/completions",
                "deepseek-reasoner",
                None,
            )
            .expect("update");
        let cred2 = vault.resolve_profile("deepseek").expect("resolve2");
        assert_eq!(cred2.model, "deepseek-reasoner");
        assert_eq!(cred2.api_key.as_deref(), Some("sk-super-secreto-9876"));

        vault.delete_profile("deepseek").expect("delete");
        assert!(vault.status_view().entries.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn endpoint_exige_https_o_loopback_exacto() {
        assert!(valid_endpoint("https://api.deepseek.com/v1/chat/completions"));
        assert!(valid_endpoint("http://127.0.0.1:7860/v1/chat/completions"));
        assert!(valid_endpoint("http://localhost:11434/v1/chat/completions"));
        assert!(valid_endpoint("http://[::1]:8080/v1/chat/completions"));
        assert!(!valid_endpoint("http://api.example.com/v1/chat/completions"));
        assert!(!valid_endpoint("http://localhost.evil.com/v1/chat/completions"));
        assert!(!valid_endpoint("https://user@api.example.com/v1/chat/completions"));
    }

    #[test]
    fn quick_ai_guarda_multiples_proveedores_cifrados_sin_pisarse() {
        let dir = temp_dir("quick-multi");
        let mut store = QuickAiStore::load(dir.clone());

        store
            .save_provider("deepseek", None, None, Some("sk-ds-1111"))
            .expect("ds");
        store
            .save_provider("claude", None, None, Some("sk-ant-2222"))
            .expect("claude");
        store
            .save_provider("openai", None, Some("gpt-4o"), Some("sk-oa-3333"))
            .expect("openai");
        store
            .save_provider("gemini", None, None, Some("AIza-gem-4444"))
            .expect("gemini");
        store
            .save_provider("openrouter", None, None, Some("sk-or-5555"))
            .expect("or");

        // En disco jamás aparece ninguna API key en texto plano.
        let disk = fs::read_to_string(dir.join(QUICK_AI_FILE)).expect("disk");
        assert!(!disk.contains("sk-ds-1111"));
        assert!(!disk.contains("sk-ant-2222"));
        assert!(!disk.contains("sk-oa-3333"));
        assert!(!disk.contains("AIza-gem-4444"));
        assert!(!disk.contains("sk-or-5555"));

        // Recargar en una instancia nueva preserva todos los proveedores.
        let mut reopened = QuickAiStore::load(dir.clone());
        assert_eq!(reopened.status_view().active_provider, "openrouter");
        assert_eq!(
            reopened.resolve(Some("deepseek")).api_key.as_deref(),
            Some("sk-ds-1111")
        );
        let claude = reopened.resolve(Some("claude"));
        assert_eq!(claude.endpoint, "https://api.anthropic.com/v1/messages");
        assert_eq!(claude.api_key.as_deref(), Some("sk-ant-2222"));
        let oa = reopened.resolve(Some("openai"));
        assert_eq!(oa.model, "gpt-4o");
        assert_eq!(oa.api_key.as_deref(), Some("sk-oa-3333"));
        assert_eq!(
            reopened.resolve(Some("gemini")).api_key.as_deref(),
            Some("AIza-gem-4444")
        );

        // Cambiar modelo sin reenviar key conserva la key existente.
        reopened
            .save_provider("deepseek", None, Some("deepseek-reasoner"), None)
            .expect("update ds");
        let ds2 = reopened.resolve(Some("deepseek"));
        assert_eq!(ds2.model, "deepseek-reasoner");
        assert_eq!(ds2.api_key.as_deref(), Some("sk-ds-1111"));

        // Borrar key de un proveedor no afecta a los demás.
        reopened.clear_provider_key("openai").expect("clear oa");
        assert!(reopened.resolve(Some("openai")).api_key.is_none());
        assert!(reopened.resolve(Some("claude")).api_key.is_some());

        let _ = fs::remove_dir_all(&dir);
    }
}
