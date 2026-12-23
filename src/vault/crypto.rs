//! Criptografía de la Bóveda y Backups: Argon2id + AES-256-GCM + OsRng.
//!
//! - Derivación de clave: Argon2id (v0x13), 19 MiB RAM (seguro en PCs de 2–4 GB),
//!   t_cost=2, p_cost=1, salt aleatorio de 16 bytes.
//! - Cifrado autenticado: AES-256-GCM con nonce aleatorio de 12 bytes y AAD de
//!   separación de dominio (un sobre de backup no puede usarse como bóveda).
//! - Cero `.unwrap()` / `.expect()` en código de producción.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

pub const ENVELOPE_VERSION: u8 = 1;
pub const DEFAULT_M_COST_KIB: u32 = 19_456; // 19 MiB (OWASP interactivo, liviano en RAM)
pub const DEFAULT_T_COST: u32 = 2;
pub const DEFAULT_P_COST: u32 = 1;

const MAX_M_COST_KIB: u32 = 262_144; // Techo de 256 MiB ante archivos maliciosos
const MAX_T_COST: u32 = 20;
const MAX_P_COST: u32 = 8;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("la frase secreta debe tener al menos 6 caracteres")]
    WeakPassphrase,
    #[error("parámetros Argon2id inválidos o fuera de rango seguro")]
    InvalidKdfParams,
    #[error("versión o formato de sobre cifrado no soportado")]
    UnsupportedEnvelope,
    #[error("codificación Base64 inválida en el sobre cifrado")]
    InvalidBase64,
    #[error("error al derivar clave con Argon2id: {0}")]
    KdfFailed(String),
    #[error("error al cifrar con AES-256-GCM")]
    EncryptFailed,
    #[error("no se pudo descifrar: frase incorrecta o datos alterados")]
    DecryptFailed,
}

/// Clave simétrica de 256 bits que se borra de memoria al salir de alcance.
pub struct MasterKey([u8; KEY_LEN]);

impl Drop for MasterKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Sobre JSON portátil para almacenar datos cifrados con AES-256-GCM + Argon2id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptedEnvelope {
    pub v: u8,
    pub kdf: String,
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

/// Genera un token criptográfico aleatorio en hexadecimal usando `OsRng`.
pub fn random_token_hex(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    OsRng.fill_bytes(&mut buf);
    let mut out = String::with_capacity(byte_len * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Deriva una clave de 32 bytes con Argon2id a partir de `passphrase` y `salt`.
pub fn derive_key(
    passphrase: &str,
    salt: &[u8],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<MasterKey, CryptoError> {
    if !(8..=MAX_M_COST_KIB).contains(&m_cost_kib)
        || !(1..=MAX_T_COST).contains(&t_cost)
        || !(1..=MAX_P_COST).contains(&p_cost)
        || salt.len() != SALT_LEN
    {
        return Err(CryptoError::InvalidKdfParams);
    }
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(KEY_LEN))
        .map_err(|e| CryptoError::KdfFailed(e.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; KEY_LEN];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| CryptoError::KdfFailed(e.to_string()))?;
    Ok(MasterKey(key))
}

/// Cifra `plaintext` con AES-256-GCM + Argon2id usando salt y nonce aleatorios de `OsRng`.
pub fn encrypt_with_passphrase(
    passphrase: &str,
    plaintext: &[u8],
    aad: &[u8],
) -> Result<EncryptedEnvelope, CryptoError> {
    encrypt_with_params(
        passphrase,
        plaintext,
        aad,
        DEFAULT_M_COST_KIB,
        DEFAULT_T_COST,
        DEFAULT_P_COST,
    )
}

pub fn encrypt_with_params(
    passphrase: &str,
    plaintext: &[u8],
    aad: &[u8],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<EncryptedEnvelope, CryptoError> {
    if passphrase.chars().count() < 6 {
        return Err(CryptoError::WeakPassphrase);
    }
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = derive_key(passphrase, &salt, m_cost_kib, t_cost, p_cost)?;
    let cipher = Aes256Gcm::new_from_slice(&key.0).map_err(|_| CryptoError::EncryptFailed)?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::EncryptFailed)?;

    Ok(EncryptedEnvelope {
        v: ENVELOPE_VERSION,
        kdf: "argon2id".to_string(),
        m_cost_kib,
        t_cost,
        p_cost,
        salt_b64: STANDARD.encode(salt),
        nonce_b64: STANDARD.encode(nonce_bytes),
        ciphertext_b64: STANDARD.encode(ciphertext),
    })
}

/// Descifra y verifica integridad de un [`EncryptedEnvelope`] con `passphrase` y `aad`.
pub fn decrypt_with_passphrase(
    passphrase: &str,
    envelope: &EncryptedEnvelope,
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if envelope.v != ENVELOPE_VERSION || envelope.kdf != "argon2id" {
        return Err(CryptoError::UnsupportedEnvelope);
    }
    let salt = STANDARD
        .decode(&envelope.salt_b64)
        .map_err(|_| CryptoError::InvalidBase64)?;
    let nonce_vec = STANDARD
        .decode(&envelope.nonce_b64)
        .map_err(|_| CryptoError::InvalidBase64)?;
    let ciphertext = STANDARD
        .decode(&envelope.ciphertext_b64)
        .map_err(|_| CryptoError::InvalidBase64)?;

    if nonce_vec.len() != NONCE_LEN {
        return Err(CryptoError::UnsupportedEnvelope);
    }

    let key = derive_key(
        passphrase,
        &salt,
        envelope.m_cost_kib,
        envelope.t_cost,
        envelope.p_cost,
    )?;
    let cipher = Aes256Gcm::new_from_slice(&key.0).map_err(|_| CryptoError::DecryptFailed)?;
    let nonce = Nonce::from_slice(&nonce_vec);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext.as_slice(),
                aad,
            },
        )
        .map_err(|_| CryptoError::DecryptFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_AAD: &[u8] = b"millm-test-aad";

    #[test]
    fn cifrado_y_descifrado_roundtrip() {
        let msg = b"sk-secreto-de-prueba-12345";
        let env = encrypt_with_passphrase("clave-maestra-segura", msg, TEST_AAD).expect("encrypt");
        assert_eq!(env.v, ENVELOPE_VERSION);
        assert_eq!(env.kdf, "argon2id");
        let plain = decrypt_with_passphrase("clave-maestra-segura", &env, TEST_AAD).expect("decrypt");
        assert_eq!(plain, msg);
    }

    #[test]
    fn rechaza_frase_incorrecta_aad_distinto_y_manipulacion() {
        let env = encrypt_with_params("clave-maestra", b"datos", TEST_AAD, 1024, 1, 1).expect("enc");
        assert!(matches!(
            decrypt_with_passphrase("otra-clave-distinta", &env, TEST_AAD),
            Err(CryptoError::DecryptFailed)
        ));
        assert!(matches!(
            decrypt_with_passphrase("clave-maestra", &env, b"otro-aad"),
            Err(CryptoError::DecryptFailed)
        ));

        let mut tampered = env.clone();
        let mut bytes = STANDARD.decode(&tampered.ciphertext_b64).expect("b64");
        bytes[0] ^= 0xFF;
        tampered.ciphertext_b64 = STANDARD.encode(bytes);
        assert!(matches!(
            decrypt_with_passphrase("clave-maestra", &tampered, TEST_AAD),
            Err(CryptoError::DecryptFailed)
        ));
    }

    #[test]
    fn rechaza_frase_debil_y_parametros_extremos() {
        assert!(matches!(
            encrypt_with_passphrase("123", b"x", TEST_AAD),
            Err(CryptoError::WeakPassphrase)
        ));
        let mut env = encrypt_with_params("clave-maestra", b"x", TEST_AAD, 1024, 1, 1).expect("enc");
        env.m_cost_kib = 999_999;
        assert!(matches!(
            decrypt_with_passphrase("clave-maestra", &env, TEST_AAD),
            Err(CryptoError::InvalidKdfParams)
        ));
    }

    #[test]
    fn salt_y_nonce_unicos_por_cifrado() {
        let e1 = encrypt_with_params("clave-maestra", b"igual", TEST_AAD, 1024, 1, 1).expect("e1");
        let e2 = encrypt_with_params("clave-maestra", b"igual", TEST_AAD, 1024, 1, 1).expect("e2");
        assert_ne!(e1.salt_b64, e2.salt_b64);
        assert_ne!(e1.nonce_b64, e2.nonce_b64);
        assert_ne!(e1.ciphertext_b64, e2.ciphertext_b64);
    }

    #[test]
    fn token_aleatorio_tiene_longitud_hex_esperada() {
        let t1 = random_token_hex(16);
        let t2 = random_token_hex(16);
        assert_eq!(t1.len(), 32);
        assert_ne!(t1, t2);
    }
}
