use crate::home::AppHome;
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::Rng;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use zql_core::{ErrorCode, ZqlError, ZqlResult};

type HmacSha256 = Hmac<Sha256>;

const GCM_NONCE_LEN: usize = 12;
pub const KEYRING_SERVICE: &str = "ZQL";
pub const KEYRING_ACCOUNT: &str = "master-key";
pub const MASTER_KEY_ENV_VAR: &str = "ZQL_MASTER_KEY";
pub const DISABLE_KEYCHAIN_ENV_VAR: &str = "ZQL_DISABLE_KEYCHAIN";

/// 主密钥离线接管与迁移结果报告（不包含任何原始密钥材料）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MasterKeyAdoptReport {
    pub target_path: PathBuf,
    pub key_fingerprint: String,
    pub db_exists: bool,
    pub db_verified: bool,
    pub verified_secrets_count: usize,
    pub keychain_synced: bool,
    pub keychain_warning: Option<String>,
    pub replaced_existing_file: bool,
}

/// AES-256-GCM + domain-separated HMAC-SHA256 service backed by a 32-byte master key
/// derived via `SHA-256(master_key_material)`.
/// Holds a pre-expanded `Aes256Gcm` cipher schedule so hot encrypt/decrypt paths never re-expand round keys.
///
/// Compatibility invariant:
/// - `self.key` (`SHA-256(master_key_material)`) is preserved unchanged for AES-256-GCM
///   encryption/decryption of persisted database secrets (`db_connection`, `storage_profile`)
///   and for `key_bytes()` compatibility with existing callers/fingerprints.
/// - Domain-separated subkeys (`derive_subkey`, `row_locator_key`, `table_cursor_key`,
///   `sign_for_domain`) derive independent 32-byte keys via `HMAC-SHA256(self.key, domain)`
///   so ephemeral HMAC tokens never reuse the raw AES-256-GCM encryption key across domains.
#[derive(Clone)]
pub struct CryptoService {
    key: [u8; 32],
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for CryptoService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CryptoService")
            .field("key", &"<redacted>")
            .finish()
    }
}

impl CryptoService {
    /// Domain separation label for ephemeral row-locator HMAC tokens.
    pub const DOMAIN_ROW_LOCATOR: &'static str = "zql:hmac:row-locator:v1";
    /// Domain separation label for ephemeral keyset table-cursor HMAC tokens.
    pub const DOMAIN_TABLE_CURSOR: &'static str = "zql:hmac:table-cursor:v1";
    /// Domain separation label for generic `CryptoService::sign` calls.
    pub const DOMAIN_GENERIC_SIGN: &'static str = "zql:hmac:generic-sign:v1";

    /// Derive the 32-byte key as `SHA-256(master_key_material.as_bytes())`.
    pub fn new(master_key_material: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(master_key_material.as_bytes());
        let digest = hasher.finalize();
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);
        let cipher = Aes256Gcm::new_from_slice(&key)
            .expect("32-byte SHA-256 digest is always a valid AES-256 key");
        Self { key, cipher }
    }

    /// Load master key material from the ZQL environment, local secret file, or OS keychain.
    /// Respects `ZQL_DISABLE_KEYCHAIN=1|true|yes` even when `use_keychain` is `true`.
    pub fn load_or_init(home: &AppHome, use_keychain: bool) -> ZqlResult<Self> {
        let env_key = std::env::var(MASTER_KEY_ENV_VAR).ok();
        Self::load_or_init_with_env(
            home,
            use_keychain,
            keychain_disabled_in_env(),
            env_key.as_deref(),
        )
    }

    pub(crate) fn load_or_init_with_env(
        home: &AppHome,
        use_keychain: bool,
        disable_keychain: bool,
        env_master_key: Option<&str>,
    ) -> ZqlResult<Self> {
        home.ensure_dirs()?;
        let allow_keychain = use_keychain && !disable_keychain;

        if let Some(env_key) = env_master_key {
            let trimmed = env_key.trim();
            if !trimmed.is_empty() {
                return Ok(Self::new(trimmed));
            }
        }

        // Check existing master key file first (deterministic across restarts in same home)
        let key_file = home.master_key_path();
        if let Some(material) = read_trimmed_file(&key_file)? {
            let _ = crate::home::restrict_file_permissions(&key_file);
            return Ok(Self::new(&material));
        }

        // Try OS Keychain if enabled and not disabled via `ZQL_DISABLE_KEYCHAIN`
        if allow_keychain
            && let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            && let Ok(secret) = entry.get_password()
            && !secret.trim().is_empty()
        {
            return Ok(Self::new(secret.trim()));
        }

        // Generate fresh 32-byte random hex master key material
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        let material = hex_encode(&raw);

        if allow_keychain
            && let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            && entry.set_password(&material).is_ok()
        {
            // Also persist file copy in home secrets dir so isolated homes remain portable
            let _ = write_secret_file(&key_file, &material, true);
            return Ok(Self::new(&material));
        }

        write_secret_file(&key_file, &material, true)?;
        Ok(Self::new(&material))
    }

    pub fn key_bytes(&self) -> &[u8; 32] {
        &self.key
    }

    /// Derive a domain-separated 32-byte subkey via `HMAC-SHA256(master_key, domain)`.
    /// Does not affect stored AES-256-GCM ciphertexts, which continue to use `self.key`.
    pub fn derive_subkey(&self, domain: &str) -> [u8; 32] {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.key)
            .expect("HMAC-SHA256 accepts 32-byte key");
        mac.update(domain.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        out
    }

    /// Domain-separated 32-byte HMAC key for [`zql_core::codec::RowLocatorCodec`].
    pub fn row_locator_key(&self) -> [u8; 32] {
        self.derive_subkey(Self::DOMAIN_ROW_LOCATOR)
    }

    /// Domain-separated 32-byte HMAC key for [`zql_core::codec::TableCursorCodec`].
    pub fn table_cursor_key(&self) -> [u8; 32] {
        self.derive_subkey(Self::DOMAIN_TABLE_CURSOR)
    }

    /// Encrypt UTF-8 plaintext with random 12-byte IV + AES-256-GCM -> `Base64(IV || ct || tag)`.
    pub fn encrypt(&self, plaintext: &str) -> ZqlResult<String> {
        let mut nonce_bytes = [0u8; GCM_NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from(nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|e| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    format!("Encrypt failed: {e}"),
                )
            })?;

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
        let nonce_arr: [u8; GCM_NONCE_LEN] = nonce_bytes.try_into().map_err(|_| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                "Ciphertext nonce length mismatch",
            )
        })?;
        let nonce = Nonce::from(nonce_arr);
        let plaintext = self.cipher.decrypt(&nonce, ct).map_err(|_| {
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

    /// Compute domain-separated `HMAC-SHA256(derive_subkey(domain), value)` (32 bytes).
    pub fn sign_for_domain(&self, domain: &str, value: &str) -> [u8; 32] {
        let subkey = self.derive_subkey(domain);
        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&subkey).expect("HMAC-SHA256 accepts 32-byte key");
        mac.update(value.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        out
    }

    /// Compute domain-separated `HMAC-SHA256` (32 bytes) using [`Self::DOMAIN_GENERIC_SIGN`].
    pub fn sign(&self, value: &str) -> [u8; 32] {
        self.sign_for_domain(Self::DOMAIN_GENERIC_SIGN, value)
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

    /// 离线接管或迁移主密钥（校验合法性、可选验证已有 SQLite 密文、0600 原子落盘并尽力同步 OS Keychain）。
    pub fn adopt_master_key(
        home: &AppHome,
        key_material: &str,
        target_file: Option<&Path>,
        verify_db: bool,
    ) -> ZqlResult<MasterKeyAdoptReport> {
        adopt_master_key(home, key_material, target_file, verify_db)
    }

    /// 与 [`adopt_master_key`] 相同，允许调用方显式控制是否同步写入 OS Keychain（便于隔离测试）。
    pub fn adopt_master_key_with_options(
        home: &AppHome,
        key_material: &str,
        target_file: Option<&Path>,
        verify_db: bool,
        sync_keychain: bool,
    ) -> ZqlResult<MasterKeyAdoptReport> {
        adopt_master_key_with_options(home, key_material, target_file, verify_db, sync_keychain)
    }
}

/// 离线接管或迁移主密钥：
/// 1. 校验密钥材料非空且不含换行/空字符；
/// 2. 若 `verify_db == true` 且 `<home>/data/zql.db` 存在，以只读方式实测解密已有凭据密文，失败时中止写入；
/// 3. 以 `0600` 权限原子写入 `<home>/secrets/zql-master.key`（或指定 `target_file`）；
/// 4. 尽力同步至 OS Keychain（当未通过 `ZQL_DISABLE_KEYCHAIN` 禁用时）。
pub fn adopt_master_key(
    home: &AppHome,
    key_material: &str,
    target_file: Option<&Path>,
    verify_db: bool,
) -> ZqlResult<MasterKeyAdoptReport> {
    adopt_master_key_with_options(
        home,
        key_material,
        target_file,
        verify_db,
        !keychain_disabled_in_env(),
    )
}

/// 与 [`adopt_master_key`] 相同，显式指定是否尝试同步 OS Keychain。
pub fn adopt_master_key_with_options(
    home: &AppHome,
    key_material: &str,
    target_file: Option<&Path>,
    verify_db: bool,
    sync_keychain: bool,
) -> ZqlResult<MasterKeyAdoptReport> {
    let trimmed = key_material.trim();
    if trimmed.is_empty() {
        return Err(ZqlError::bad_request(
            crate::i18n::StoreMsg::MasterKeyEmpty.text(),
        ));
    }
    if trimmed.contains(['\0', '\r', '\n']) {
        return Err(ZqlError::bad_request(
            crate::i18n::StoreMsg::MasterKeyInvalidChars.text(),
        ));
    }

    let crypto = CryptoService::new(trimmed);
    let key_fingerprint = CryptoService::sha256_hex(crypto.key_bytes())[..16].to_string();

    let db_path = home.db_path();
    let db_exists = db_path.is_file();
    let mut db_verified = false;
    let mut verified_secrets_count = 0usize;

    if verify_db && db_exists {
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                crate::i18n::format_master_key_db_open_failed(db_path.display(), e),
            )
        })?;
        verified_secrets_count =
            crate::db::verify_stored_secrets_count(&conn, &crypto).map_err(|e| {
                ZqlError::bad_request(crate::i18n::format_master_key_decrypt_failed(e.message))
            })?;
        db_verified = true;
    }

    let target_path = target_file
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.master_key_path());
    let replaced_existing_file = target_path.exists();
    // Only tighten parent directory permissions when writing inside `<home>/secrets/`;
    // never `chmod 0700` arbitrary user-supplied parent dirs such as `/tmp` or `$HOME`.
    let restrict_parent = target_file.is_none()
        || target_path
            .parent()
            .is_some_and(|p| p == home.secrets_dir().as_path());
    write_secret_file(&target_path, trimmed, restrict_parent)?;

    let (keychain_synced, keychain_warning) = if sync_keychain {
        match keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT) {
            Ok(entry) => match entry.set_password(trimmed) {
                Ok(()) => (true, None),
                Err(e) => (false, Some(crate::i18n::format_keychain_sync_failed(e))),
            },
            Err(e) => (false, Some(crate::i18n::format_keychain_unavailable(e))),
        }
    } else {
        (false, None)
    };

    Ok(MasterKeyAdoptReport {
        target_path,
        key_fingerprint,
        db_exists,
        db_verified,
        verified_secrets_count,
        keychain_synced,
        keychain_warning,
        replaced_existing_file,
    })
}

pub(crate) fn parse_disable_keychain_flag(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn keychain_disabled_in_env() -> bool {
    let val = std::env::var(DISABLE_KEYCHAIN_ENV_VAR).ok();
    parse_disable_keychain_flag(val.as_deref())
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
        Self::encrypt_format(payload_json, passphrase, iterations)
    }

    fn archive_aad(header: &ConfigArchiveHeader) -> ZqlResult<Vec<u8>> {
        serde_json::to_vec(header).map_err(|_| {
            ZqlError::internal(crate::i18n::StoreMsg::ArchiveHeaderEncodeFailed.text())
        })
    }

    fn encrypt_format(
        payload_json: &str,
        passphrase: &str,
        iterations: Option<u32>,
    ) -> ZqlResult<EncryptedConfigArchive> {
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
            format: Self::FORMAT.into(),
            version: Self::VERSION,
            kdf: Self::KDF.into(),
            iterations: iters,
            salt: B64.encode(salt),
            iv: B64.encode(iv),
        };
        let aad = Self::archive_aad(&header)?;
        let mut derived = [0u8; 32];
        pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, iters, &mut derived);

        let cipher = Aes256Gcm::new_from_slice(&derived).map_err(|e| {
            ZqlError::new(500, ErrorCode::InternalError, format!("Cipher init: {e}"))
        })?;
        let nonce = Nonce::from(iv);
        let ct = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: payload_json.as_bytes(),
                    aad: &aad,
                },
            )
            .map_err(|e| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    format!("Archive encrypt: {e}"),
                )
            })?;

        Ok(EncryptedConfigArchive {
            header,
            ciphertext: B64.encode(ct),
        })
    }

    pub fn decrypt(archive: &EncryptedConfigArchive, passphrase: &str) -> ZqlResult<String> {
        Self::decrypt_format(archive, passphrase)
    }

    fn decrypt_format(archive: &EncryptedConfigArchive, passphrase: &str) -> ZqlResult<String> {
        if archive.header.format != Self::FORMAT {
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
        if archive.header.kdf != Self::KDF {
            return Err(ZqlError::bad_request(format!(
                "Unsupported archive KDF: {}",
                archive.header.kdf
            )));
        }
        if !(Self::MIN_ITERATIONS..=Self::MAX_ITERATIONS).contains(&archive.header.iterations) {
            return Err(ZqlError::bad_request(
                "Archive PBKDF2 iterations out of allowed range",
            ));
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
        pbkdf2_hmac::<Sha256>(
            passphrase.as_bytes(),
            &salt,
            archive.header.iterations,
            &mut derived,
        );

        let iv_arr: [u8; GCM_NONCE_LEN] = iv
            .try_into()
            .map_err(|_| ZqlError::bad_request("Invalid archive IV length"))?;
        let nonce = Nonce::from(iv_arr);
        let cipher = Aes256Gcm::new_from_slice(&derived).map_err(|e| {
            ZqlError::new(500, ErrorCode::InternalError, format!("Cipher init: {e}"))
        })?;
        let plaintext = cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &ct,
                    aad: &aad,
                },
            )
            .map_err(|_| {
                ZqlError::bad_request(
                    "Failed to decrypt config archive: wrong passphrase or tampered archive",
                )
            })?;

        String::from_utf8(plaintext)
            .map_err(|e| ZqlError::bad_request(format!("Archive payload is not valid UTF-8: {e}")))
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

fn write_secret_file(path: &Path, content: &str, restrict_parent: bool) -> ZqlResult<()> {
    let parent = path.parent().ok_or_else(|| {
        ZqlError::bad_request(crate::i18n::format_key_file_missing_parent(path.display()))
    })?;
    std::fs::create_dir_all(parent).map_err(|e| {
        ZqlError::new(
            500,
            ErrorCode::InternalError,
            format!("Failed to create {}: {e}", parent.display()),
        )
    })?;
    if restrict_parent {
        crate::home::restrict_dir_permissions(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("zql-master.key");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", uuid::Uuid::new_v4()));

    let write_result = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ZqlError::new(
            500,
            ErrorCode::InternalError,
            format!("Failed to atomically write {}: {e}", path.display()),
        ));
    }
    Ok(())
}
