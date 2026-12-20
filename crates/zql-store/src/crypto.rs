use crate::home::AppHome;
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

type HmacSha256 = Hmac<Sha256>;

const GCM_NONCE_LEN: usize = 12;
pub const KEYRING_SERVICE: &str = "ZQL";
pub const KEYRING_ACCOUNT: &str = "master-key";
pub const MASTER_KEY_ENV_VAR: &str = "ZQL_MASTER_KEY";

/// AES-256-GCM + HMAC-SHA256 service backed by a 32-byte key derived via `SHA-256(master_key_material)`.
#[derive(Clone)]
pub struct CryptoService {
    key: [u8; 32],
}

impl std::fmt::Debug for CryptoService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CryptoService")
            .field("key", &"<redacted>")
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopSecretFile {
    master_key: String,
}

impl CryptoService {
    /// Derive the 32-byte key as `SHA-256(master_key_material.as_bytes())`.
    pub fn new(master_key_material: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(master_key_material.as_bytes());
        let digest = hasher.finalize();
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);
        Self { key }
    }

    /// Load master key material from:
    /// 1. `ZQL_MASTER_KEY` environment variable (if non-empty)
    /// 2. Existing `<home>/secrets/zql-master.key` or `<home>/desktop-secret.json`
    /// 3. OS Keychain (`ZQL` / `master-key`) when `use_keychain` is true
    /// 4. Generate a fresh 32-byte random hex key, persisting to Keychain (best-effort) and `<home>/secrets/zql-master.key`.
    pub fn load_or_init(home: &AppHome, use_keychain: bool) -> ZqlResult<Self> {
        home.ensure_dirs()?;

        if let Ok(env_key) = std::env::var(MASTER_KEY_ENV_VAR) {
            let trimmed = env_key.trim();
            if !trimmed.is_empty() {
                return Ok(Self::new(trimmed));
            }
        }

        // Check existing master key file first (deterministic across restarts in same home)
        let key_file = home.master_key_path();
        if let Some(material) = read_trimmed_file(&key_file)? {
            return Ok(Self::new(&material));
        }

        // Check legacy desktop-secret.json fallback
        let desktop_secret = home.desktop_secret_path();
        if desktop_secret.is_file() {
            let raw = std::fs::read_to_string(&desktop_secret).map_err(|e| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    format!("Failed to read {}: {e}", desktop_secret.display()),
                )
            })?;
            if let Ok(parsed) = serde_json::from_str::<DesktopSecretFile>(&raw)
                && !parsed.master_key.trim().is_empty()
            {
                return Ok(Self::new(parsed.master_key.trim()));
            }
        }

        // Try OS Keychain if enabled
        if use_keychain && let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            && let Ok(secret) = entry.get_password()
                && !secret.trim().is_empty()
            {
                return Ok(Self::new(secret.trim()));
            }

        // Generate fresh 32-byte random hex master key material
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        let material = hex_encode(&raw);

        if use_keychain
            && let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            && entry.set_password(&material).is_ok()
        {
            // Also persist file copy in home secrets dir so isolated homes remain portable
            let _ = write_secret_file(&key_file, &material);
            return Ok(Self::new(&material));
        }

        write_secret_file(&key_file, &material)?;
        Ok(Self::new(&material))
    }

    pub fn key_bytes(&self) -> &[u8; 32] {
        &self.key
    }

    /// Encrypt UTF-8 plaintext with random 12-byte IV + AES-256-GCM -> `Base64(IV || ct || tag)`.
    pub fn encrypt(&self, plaintext: &str) -> ZqlResult<String> {
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| ZqlError::new(500, ErrorCode::InternalError, format!("Cipher init: {e}")))?;
        let mut nonce_bytes = [0u8; GCM_NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| ZqlError::new(500, ErrorCode::InternalError, format!("Encrypt failed: {e}")))?;

        let mut combined = Vec::with_capacity(GCM_NONCE_LEN + ciphertext.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ciphertext);
        Ok(B64.encode(combined))
    }

    /// Decrypt `Base64(IV || ct || tag)` back to UTF-8 plaintext.
    pub fn decrypt(&self, encoded: &str) -> ZqlResult<String> {
        let combined = B64.decode(encoded.trim()).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Invalid base64 ciphertext: {e}"),
            )
        })?;
        if combined.len() < GCM_NONCE_LEN + 16 {
            return Err(ZqlError::new(
                500,
                ErrorCode::InternalError,
                "Ciphertext is truncated",
            ));
        }
        let (nonce_bytes, ct) = combined.split_at(GCM_NONCE_LEN);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| ZqlError::new(500, ErrorCode::InternalError, format!("Cipher init: {e}")))?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(nonce_bytes), ct)
            .map_err(|_| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    "Failed to decrypt secret: master key mismatch or corrupted ciphertext",
                )
            })?;
        String::from_utf8(plaintext).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Decrypted secret is not valid UTF-8: {e}"),
            )
        })
    }

    /// Encrypt an optional plaintext value (`None` or empty returns `Ok(None)`).
    pub fn encrypt_opt(&self, plaintext: Option<&str>) -> ZqlResult<Option<String>> {
        match plaintext {
            Some(s) if !s.is_empty() => Ok(Some(self.encrypt(s)?)),
            _ => Ok(None),
        }
    }

    /// Decrypt an optional ciphertext value.
    pub fn decrypt_opt(&self, encoded: Option<&str>) -> ZqlResult<Option<String>> {
        match encoded {
            Some(s) if !s.is_empty() => Ok(Some(self.decrypt(s)?)),
            _ => Ok(None),
        }
    }

    /// Compute `HMAC-SHA256(key, value)` (32 bytes) for row locators / table cursors.
    pub fn sign(&self, value: &str) -> [u8; 32] {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.key)
            .expect("HMAC-SHA256 accepts 32-byte key");
        mac.update(value.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        out
    }

    /// Compute hex-encoded `HMAC-SHA256(secret, payload)` (used for webhook signatures).
    pub fn hmac_sha256_hex(secret: &str, payload: &[u8]) -> String {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes())
            .expect("HMAC-SHA256 accepts any key size");
        mac.update(payload);
        hex_encode(&mac.finalize().into_bytes())
    }

    /// Compute lowercase hex SHA-256 digest.
    pub fn sha256_hex(data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(data);
        hex_encode(&hasher.finalize())
    }
}

/// Encrypted configuration archive (`zql-config-archive` v1) using PBKDF2-HMAC-SHA256 + AES-256-GCM with header AAD.
pub struct ConfigArchiveCrypto;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigArchiveHeader {
    pub format: String,
    pub version: u32,
    pub kdf: String,
    pub iterations: u32,
    pub salt: String,
    pub iv: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedConfigArchive {
    pub header: ConfigArchiveHeader,
    pub ciphertext: String,
}

impl ConfigArchiveCrypto {
    pub const FORMAT: &'static str = "zql-config-archive";
    pub const VERSION: u32 = 1;
    pub const KDF: &'static str = "PBKDF2-HMAC-SHA256";
    pub const DEFAULT_ITERATIONS: u32 = 210_000;
    pub const MIN_ITERATIONS: u32 = 100_000;
    pub const MAX_ITERATIONS: u32 = 5_000_000;
    pub const SALT_LEN: usize = 16;
    pub const MIN_PASSPHRASE_LEN: usize = 12;

    pub fn encrypt(
        payload_json: &str,
        passphrase: &str,
        iterations: Option<u32>,
    ) -> ZqlResult<EncryptedConfigArchive> {
        Self::encrypt_format(payload_json,passphrase,iterations,false)
    }

    const LEGACY_FORMAT:&'static str="mydatadev-config-archive";
    const LEGACY_KDF:&'static str="PBKDF2WithHmacSHA256";
    pub const LEGACY_CIPHER:&'static str="AES/GCM/NoPadding";

    pub(crate) fn encrypt_legacy(payload_json:&str,passphrase:&str)->ZqlResult<EncryptedConfigArchive>{
        Self::encrypt_format(payload_json,passphrase,None,true)
    }

    fn archive_aad(h:&ConfigArchiveHeader)->ZqlResult<Vec<u8>>{
        if h.format==Self::LEGACY_FORMAT {
            Ok(format!("{}|{}|{}|{}|{}|{}|{}",h.format,h.version,h.kdf,h.iterations,h.salt,Self::LEGACY_CIPHER,h.iv).into_bytes())
        }else{
            serde_json::to_vec(h).map_err(|_|ZqlError::internal("归档头编码失败。"))
        }
    }

    fn encrypt_format(payload_json:&str,passphrase:&str,iterations:Option<u32>,legacy:bool)->ZqlResult<EncryptedConfigArchive>{
        if passphrase.chars().count() < Self::MIN_PASSPHRASE_LEN {
            return Err(ZqlError::bad_request(format!(
                "Archive passphrase must be at least {} characters",
                Self::MIN_PASSPHRASE_LEN
            )));
        }
        let iters = iterations.unwrap_or(Self::DEFAULT_ITERATIONS);
        if !(Self::MIN_ITERATIONS..=Self::MAX_ITERATIONS).contains(&iters) {
            return Err(ZqlError::bad_request(format!(
                "PBKDF2 iterations must be between {} and {}",
                Self::MIN_ITERATIONS,
                Self::MAX_ITERATIONS
            )));
        }

        let mut salt = [0u8; Self::SALT_LEN];
        let mut iv = [0u8; GCM_NONCE_LEN];
        rand::rng().fill_bytes(&mut salt);
        rand::rng().fill_bytes(&mut iv);

        let header = ConfigArchiveHeader {
            format: if legacy {Self::LEGACY_FORMAT}else{Self::FORMAT}.into(),
            version: Self::VERSION,
            kdf: if legacy {Self::LEGACY_KDF}else{Self::KDF}.into(),
            iterations: iters,
            salt: B64.encode(salt),
            iv: B64.encode(iv),
        };
        let aad = Self::archive_aad(&header)?;
        let mut derived = [0u8; 32];
        pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, iters, &mut derived);

        let cipher = Aes256Gcm::new_from_slice(&derived)
            .map_err(|e| ZqlError::new(500, ErrorCode::InternalError, format!("Cipher init: {e}")))?;
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: payload_json.as_bytes(),
                    aad: &aad,
                },
            )
            .map_err(|e| {
                ZqlError::new(500, ErrorCode::InternalError, format!("Archive encrypt: {e}"))
            })?;

        Ok(EncryptedConfigArchive {
            header,
            ciphertext: B64.encode(ct),
        })
    }

    pub fn decrypt(archive: &EncryptedConfigArchive, passphrase: &str) -> ZqlResult<String> {
        Self::decrypt_format(archive,passphrase,Self::FORMAT,Self::KDF)
    }

    pub(crate) fn decrypt_legacy(archive:&EncryptedConfigArchive,passphrase:&str)->ZqlResult<String>{
        Self::decrypt_format(archive,passphrase,Self::LEGACY_FORMAT,Self::LEGACY_KDF)
    }

    fn decrypt_format(archive:&EncryptedConfigArchive,passphrase:&str,format:&str,kdf:&str)->ZqlResult<String>{
        if archive.header.format != format {
            return Err(ZqlError::bad_request(format!(
                "Unsupported archive format: {}",
                archive.header.format
            )));
        }
        if archive.header.version != Self::VERSION {
            return Err(ZqlError::bad_request(format!(
                "Unsupported archive version: {}",
                archive.header.version
            )));
        }
        if archive.header.kdf != kdf {
            return Err(ZqlError::bad_request(format!(
                "Unsupported archive KDF: {}",
                archive.header.kdf
            )));
        }
        if !(Self::MIN_ITERATIONS..=Self::MAX_ITERATIONS).contains(&archive.header.iterations) {
            return Err(ZqlError::bad_request("Archive PBKDF2 iterations out of allowed range"));
        }
        if passphrase.is_empty() {
            return Err(ZqlError::bad_request("Archive passphrase is required"));
        }

        let salt = B64
            .decode(archive.header.salt.trim())
            .map_err(|_| ZqlError::bad_request("Invalid archive salt"))?;
        if salt.len() != Self::SALT_LEN {
            return Err(ZqlError::bad_request("Invalid archive salt length"));
        }
        let iv = B64
            .decode(archive.header.iv.trim())
            .map_err(|_| ZqlError::bad_request("Invalid archive IV"))?;
        if iv.len() != GCM_NONCE_LEN {
            return Err(ZqlError::bad_request("Invalid archive IV length"));
        }
        let ct = B64
            .decode(archive.ciphertext.trim())
            .map_err(|_| ZqlError::bad_request("Invalid archive ciphertext"))?;

        let aad = Self::archive_aad(&archive.header)?;
        let mut derived = [0u8; 32];
        pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, archive.header.iterations, &mut derived);

        let cipher = Aes256Gcm::new_from_slice(&derived)
            .map_err(|e| ZqlError::new(500, ErrorCode::InternalError, format!("Cipher init: {e}")))?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&iv),
                Payload { msg: &ct, aad: &aad },
            )
            .map_err(|_| {
                ZqlError::bad_request(
                    "Failed to decrypt config archive: wrong passphrase or tampered archive",
                )
            })?;

        String::from_utf8(plaintext).map_err(|e| {
            ZqlError::bad_request(format!("Archive payload is not valid UTF-8: {e}"))
        })
    }
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn read_trimmed_file(path: &Path) -> ZqlResult<Option<String>> {
    if !path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(path).map_err(|e| {
        ZqlError::new(
            500,
            ErrorCode::InternalError,
            format!("Failed to read {}: {e}", path.display()),
        )
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

fn write_secret_file(path: &Path, content: &str) -> ZqlResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to create {}: {e}", parent.display()),
            )
        })?;
    }
    std::fs::write(path, content).map_err(|e| {
        ZqlError::new(
            500,
            ErrorCode::InternalError,
            format!("Failed to write {}: {e}", path.display()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}
