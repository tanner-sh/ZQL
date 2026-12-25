use crate::i18n::drivers::{
    DriverMsg, format_ssh_auth_failed, format_ssh_bind_local_port_failed,
    format_ssh_connect_failed, format_ssh_connect_timeout, format_ssh_read_local_port_failed,
};
use zql_core::{ErrorCode, ZqlError, ZqlResult, SshAuthMode, SshTunnelConfig};
use russh::client::{self, AuthResult, Config, Handle};
use russh::keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_SSH_CONNECT_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_SSH_AUTH_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_SSH_HEARTBEAT_SECS: u64 = 30;

struct TunnelHandler {
    expected_fingerprint: Option<String>,
    skip_host_key_check: bool,
}

impl client::Handler for TunnelHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if self.skip_host_key_check {
            return Ok(true);
        }
        let Some(expected) = self
            .expected_fingerprint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            // Host key verification enabled by default: require explicit fingerprint
            return Ok(false);
        };
        let actual = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        Ok(host_key_fingerprint_matches(&actual, expected))
    }
}

/// Compare two SSH SHA-256 Base64 fingerprints with case-insensitive `SHA256:` prefix stripping
/// and exact case-sensitive constant-time Base64 comparison (P1-4).
pub(crate) fn host_key_fingerprint_matches(actual: &str, expected: &str) -> bool {
    fn normalize(raw: &str) -> &str {
        let trimmed = raw.trim();
        let without_prefix = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("sha256:") {
            &trimmed[7..]
        } else {
            trimmed
        };
        without_prefix.trim().trim_end_matches('=')
    }
    let a = normalize(actual).as_bytes();
    let b = normalize(expected).as_bytes();
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Active SSH local port-forwarding tunnel bound to a connection pool's lifecycle.
pub struct SshTunnelGuard {
    local_port: u16,
    shutdown: CancellationToken,
    alive: Arc<AtomicBool>,
    handle: Arc<Handle<TunnelHandler>>,
}

impl SshTunnelGuard {
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Real-time liveness check combining local forwarding task state and underlying SSH session state.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
            && !self.shutdown.is_cancelled()
            && !self.handle.is_closed()
    }
}

impl Drop for SshTunnelGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.shutdown.cancel();
    }
}

/// Establishes SSH local port forwarding (`127.0.0.1:<ephemeral>` -> `target_host:target_port`).
pub struct SshTunnelManager;

impl SshTunnelManager {
    pub async fn open_tunnel(
        ssh: &SshTunnelConfig,
        target_host: &str,
        target_port: u16,
    ) -> ZqlResult<SshTunnelGuard> {
        if ssh.host.trim().is_empty() {
            return Err(ZqlError::bad_request(DriverMsg::SshHostEmpty.text()));
        }
        if !ssh.skip_host_key_check
            && ssh
                .server_fingerprint
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ZqlError::bad_request(
                DriverMsg::SshFingerprintRequired.text(),
            ));
        }

        let cfg = Arc::new(Config {
            keepalive_interval: Some(Duration::from_secs(DEFAULT_SSH_HEARTBEAT_SECS)),
            keepalive_max: 3,
            ..Config::default()
        });

        let handler = TunnelHandler {
            expected_fingerprint: ssh.server_fingerprint.clone(),
            skip_host_key_check: ssh.skip_host_key_check,
        };

        let port = if ssh.port == 0 { 22 } else { ssh.port };
        let mut handle = tokio::time::timeout(
            Duration::from_secs(DEFAULT_SSH_CONNECT_TIMEOUT_SECS),
            client::connect(cfg, (ssh.host.as_str(), port), handler),
        )
        .await
        .map_err(|_| {
            ZqlError::new(
                504,
                ErrorCode::ConnectionTestFailed,
                format_ssh_connect_timeout(&ssh.host, port),
            )
        })?
        .map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format_ssh_connect_failed(e),
            )
        })?;

        let auth_result = tokio::time::timeout(
            Duration::from_secs(DEFAULT_SSH_AUTH_TIMEOUT_SECS),
            async {
                match ssh.auth_mode {
                    SshAuthMode::Password => {
                        let pwd = ssh.password.as_deref().unwrap_or("");
                        handle.authenticate_password(&ssh.username, pwd).await
                    }
                    SshAuthMode::PrivateKey => {
                        let pem = ssh.private_key.as_deref().ok_or_else(|| {
                            russh::Error::NotAuthenticated
                        })?;
                        let pass = ssh
                            .passphrase
                            .as_deref()
                            .filter(|s| !s.is_empty());
                        let key = decode_secret_key(pem, pass)
                            .map_err(|_| russh::Error::NotAuthenticated)?;
                        let hash_alg = handle.best_supported_rsa_hash().await?.flatten();
                        handle
                            .authenticate_publickey(
                                &ssh.username,
                                PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg),
                            )
                            .await
                    }
                }
            },
        )
        .await
        .map_err(|_| {
            ZqlError::new(
                504,
                ErrorCode::ConnectionTestFailed,
                DriverMsg::SshAuthTimeout.text(),
            )
        })?
        .map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format_ssh_auth_failed(e),
            )
        })?;

        if !matches!(auth_result, AuthResult::Success) {
            return Err(ZqlError::new(
                401,
                ErrorCode::ConnectionTestFailed,
                DriverMsg::SshAuthRejected.text(),
            ));
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
            ZqlError::internal(format_ssh_bind_local_port_failed(e))
        })?;
        let local_port = listener
            .local_addr()
            .map_err(|e| ZqlError::internal(format_ssh_read_local_port_failed(e)))?
            .port();

        let shared_handle = Arc::new(handle);
        let bg_handle = shared_handle.clone();
        let shutdown = CancellationToken::new();
        let bg_shutdown = shutdown.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let bg_alive = alive.clone();
        let dst_host = target_host.to_string();
        let dst_port = u32::from(target_port);

        tokio::spawn(async move {
            let mut forwarders: JoinSet<()> = JoinSet::new();
            loop {
                if bg_handle.is_closed() {
                    bg_alive.store(false, Ordering::Release);
                    break;
                }
                tokio::select! {
                    _ = bg_shutdown.cancelled() => {
                        bg_alive.store(false, Ordering::Release);
                        break;
                    }
                    Some(_) = forwarders.join_next(), if !forwarders.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((mut inbound, peer)) = accepted else {
                            bg_alive.store(false, Ordering::Release);
                            break;
                        };
                        let h = bg_handle.clone();
                        let alive_ref = bg_alive.clone();
                        let target = dst_host.clone();
                        let fwd_shutdown = bg_shutdown.clone();
                        forwarders.spawn(async move {
                            let chan_res = tokio::select! {
                                _ = fwd_shutdown.cancelled() => return,
                                res = h.channel_open_direct_tcpip(
                                    target,
                                    dst_port,
                                    peer.ip().to_string(),
                                    u32::from(peer.port()),
                                ) => res,
                            };
                            match chan_res {
                                Ok(channel) => {
                                    let mut ssh_stream = channel.into_stream();
                                    tokio::select! {
                                        _ = fwd_shutdown.cancelled() => {}
                                        _ = tokio::io::copy_bidirectional(&mut inbound, &mut ssh_stream) => {}
                                    }
                                }
                                Err(_) => {
                                    if h.is_closed() {
                                        alive_ref.store(false, Ordering::Release);
                                    }
                                }
                            }
                        });
                    }
                }
            }
            bg_alive.store(false, Ordering::Release);
            forwarders.abort_all();
            while forwarders.join_next().await.is_some() {}
            if !bg_handle.is_closed() {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    bg_handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
                )
                .await;
            }
        });

        Ok(SshTunnelGuard {
            local_port,
            shutdown,
            alive,
            handle: shared_handle,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_key_fingerprint_is_case_sensitive_on_base64_and_accepts_lowercase_prefix() {
        let actual = "SHA256:AbCdEf0123456789+/GhIjKlMnOpQrStUvWxYz12345";
        assert!(host_key_fingerprint_matches(actual, actual));
        assert!(host_key_fingerprint_matches(
            actual,
            "sha256:AbCdEf0123456789+/GhIjKlMnOpQrStUvWxYz12345"
        ));
        assert!(host_key_fingerprint_matches(
            actual,
            "  SHA256:AbCdEf0123456789+/GhIjKlMnOpQrStUvWxYz12345=  "
        ));
        assert!(host_key_fingerprint_matches(
            actual,
            "AbCdEf0123456789+/GhIjKlMnOpQrStUvWxYz12345"
        ));
        // Differing case in Base64 payload must NOT match (Base64 is case-sensitive)
        assert!(!host_key_fingerprint_matches(
            actual,
            "SHA256:abcdef0123456789+/ghijklmnopqrstuvwxyz12345"
        ));
        assert!(!host_key_fingerprint_matches(
            actual,
            "sha256:abCdEf0123456789+/GhIjKlMnOpQrStUvWxYz12345"
        ));
        assert!(!host_key_fingerprint_matches(actual, ""));
        assert!(!host_key_fingerprint_matches(actual, "sha256:"));
    }
}
