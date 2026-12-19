# Verified Workspace Dependencies (`NewDataDev`)

All dependencies below were resolved and verified via `cargo check` (`29.54s` cold download + native C compilation, **0 errors**) on this machine:
- macOS 27.3 (`arm64`), `rustc 1.100.1`, Edition `2024`
- Command Line Tools only (no full Xcode, no `cmake`, no `pkg-config`, no OpenSSL)
- Aligned with `crates/mdd-core/Cargo.toml` (`digest 0.10` / `sha2 0.10` / `hmac 0.12` / `base64 0.22` / `quick-xml 0.37` / `zip 2` family)

## Verified `[workspace.dependencies]` Block

```toml
[workspace.package]
version = "1.0.3"
edition = "2024"
license = "Apache-2.0"

[workspace.dependencies]
# Internal workspace crates
mdd-core = { path = "crates/mdd-core" }
mdd-store = { path = "crates/mdd-store" }
mdd-dialects = { path = "crates/mdd-dialects" }
mdd-engine = { path = "crates/mdd-engine" }
mdd-ops = { path = "crates/mdd-ops" }
mdd-server = { path = "crates/mdd-server" }
mdd-ui-shell = { path = "crates/mdd-ui-shell" }
mdd-ui-sql = { path = "crates/mdd-ui-sql" }
mdd-ui-table = { path = "crates/mdd-ui-table" }
mdd-ui-mgmt = { path = "crates/mdd-ui-mgmt" }

# GPUI + UI Components (includes runtime_shaders + Tree-sitter SQL & JSON highlighting)
gpui-kit = { version = "1.0.0", default-features = false, features = ["gpui-pre", "component", "assets", "tree-sitter-sql"] }

# Async runtime & networking
tokio = { version = "1", features = ["full"] }
tokio-util = { version = "0.7", features = ["compat", "codec", "io"] }
futures = "0.3"
async-trait = "0.1"
bytes = "1"

# Embedded HTTP / MCP server & HTTP client (pure-Rust rustls, zero OpenSSL)
axum = { version = "0.8", features = ["json", "macros"] }
tower-http = { version = "0.7", features = ["cors", "trace"] }
reqwest = { version = "0.13", default-features = false, features = ["rustls-no-provider", "charset", "http2", "json", "stream"] }
rustls = { version = "0.23", default-features = false, features = ["ring", "logging", "std", "tls12"] }
rustls-native-certs = "0.8"
webpki-roots = "1"

# Database drivers (bundled SQLite + pure-Rust PG / MySQL / MSSQL with rustls)
rusqlite = { version = "0.34", features = ["bundled"] }
tokio-postgres = { version = "0.7", features = ["with-chrono-0_4", "with-serde_json-1", "with-uuid-1"] }
tokio-postgres-rustls = { version = "0.14", default-features = false, features = ["ring", "native-certs"] }
mysql_async = { version = "0.37", default-features = false, features = ["default-rustls-ring", "chrono"] }
tiberius = { version = "0.13", default-features = false, features = ["tds80", "rustls-webpki-roots", "chrono", "sql-browser-tokio"] }

# SQL parsing & caching
sqlparser = "0.64"
moka = { version = "0.12", features = ["future"] }

# SSH tunnels, SFTP, FTP/FTPS (rustls+ring, zero OpenSSL)
russh = { version = "0.66", default-features = false, features = ["flate2", "ring", "cipher-aes-cbc", "cipher-aes-ctr", "cipher-aes-gcm", "kex-dh", "kex-ecdh", "key-ecdsa", "key-rsa", "key-encryption"] }
russh-sftp = "4"
suppaftp = { version = "13.1", default-features = false, features = ["tokio-rustls-ring"] }

# Cryptography & OS keychain (aligned with mdd-core digest 0.10 family)
aes-gcm = "0.10"
pbkdf2 = { version = "0.12", features = ["hmac"] }
hmac = "0.12"
sha2 = "0.10"
argon2 = "0.5"
keyring = { version = "3.6", features = ["apple-native"] }

# Serialization, archives, XML/CSV, time, cron
serde = { version = "1", features = ["derive"] }
serde_json = "1"
zip = { version = "2", default-features = false, features = ["deflate"] }
flate2 = "1"
quick-xml = "0.37"
csv = "1"
chrono = { version = "0.4", features = ["serde"] }
chrono-tz = "0.10"
cron = "0.15"

# CLI, utilities, errors, logging
clap = { version = "4", features = ["derive"] }
rustyline = "15"
thiserror = "2"
anyhow = "1"
uuid = { version = "1", features = ["v4", "serde"] }
base64 = "0.22"
rand = "0.9"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "fmt", "json"] }
```

## Important Build & Runtime Caveats

1. **Install `rustls` default crypto provider once at startup (`mdd-app` & `mdd-cli` & test harnesses)**:
   - `tiberius 0.13` transitively activates `rustls/aws_lc_rs` (`aws-lc-sys 0.48.0`, which compiles cleanly via `cc` on macOS arm64 without `cmake`), while `mysql_async`, `tokio-postgres-rustls`, `russh`, and `suppaftp` activate `rustls/ring`.
   - When both `ring` and `aws-lc-rs` features are enabled in `rustls 0.23`, `rustls` **requires** calling:
     ```rust
     let _ = rustls::crypto::ring::default_provider().install_default();
     ```
     once at process startup before opening any TLS connection (`reqwest`, `tokio-postgres-rustls`, `mysql_async`, `tiberius`, `suppaftp`). Otherwise `rustls::ClientConfig::builder()` will panic with `"Could not automatically determine the process-level CryptoProvider"`.
2. **All native C crates compile cleanly with Apple `clang` (`cc` crate) — zero `cmake`/`pkg-config`/OpenSSL**:
   - Verified native builds: `libsqlite3-sys 0.32.0`, `tree-sitter 0.27.3`, `tree-sitter-sequel 0.3.13`, `tree-sitter-json 0.24.8`, `ring 0.17.14`, `aws-lc-sys 0.48.0`.
   - Do **not** enable `native-tls`, `vendored-openssl`, or `tiberius`'s `integrated-auth-gssapi` (`libgssapi`).
3. **Keyring platform feature**:
   - `keyring = { version = "3.6", features = ["apple-native"] }` uses macOS Keychain via `security-framework` with the standard `keyring::Entry::new(service, user)` API. On Linux/Windows later, gate `linux-native` / `windows-native` behind `[target.'cfg(...)'.dependencies]`.
4. **RustCrypto version alignment**:
   - Keep `sha2 0.10`, `hmac 0.12`, `pbkdf2 0.12`, `aes-gcm 0.10`, `argon2 0.5`, `rand 0.9` together (do not mix with `sha2 0.11` / `hmac 0.13` / `aes-gcm 0.11`, which use `digest 0.11` and are incompatible with `mdd-core`).
5. **SQLite (`rusqlite 0.34`)**:
   - `rusqlite 0.34` (`libsqlite3-sys 0.32.0`, bundled SQLite) compiled cleanly; keep `features = ["bundled"]` so it never depends on system SQLite headers or `pkg-config`.
6. **Tree-sitter SQL & JSON highlighting**:
   - `gpui-kit` with `"tree-sitter-sql"` enables both `"sql"` and `"json"` languages for `EditorState::new(window, cx).language("sql")`.
