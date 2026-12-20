use zql_core::{ErrorCode, ZqlError, ZqlResult, SshAuthMode, SshTunnelConfig};
use russh::client::{self, AuthResult, Config, Handle};
use russh::keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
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
        fn norm(s: &str) -> &str {
            s.trim().trim_start_matches("SHA256:").trim_end_matches('=')
        }
        Ok(norm(&actual).eq_ignore_ascii_case(norm(expected)))
    }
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
            return Err(ZqlError::bad_request("SSH 跳板机地址不能为空。"));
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
                "已开启 SSH 主机指纹校验，请填写服务器 SHA256 指纹，或显式勾选跳过主机密钥校验。",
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
                format!("连接 SSH 跳板机 {}:{} 超时。", ssh.host, port),
            )
        })?
        .map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format!("连接 SSH 跳板机失败（或主机指纹不匹配）：{e}"),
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
            ZqlError::new(504, ErrorCode::ConnectionTestFailed, "SSH 跳板机认证超时。")
        })?
        .map_err(|e| {
            ZqlError::new(502, ErrorCode::ConnectionTestFailed, format!("SSH 跳板机认证失败：{e}"))
        })?;

        if !matches!(auth_result, AuthResult::Success) {
            return Err(ZqlError::new(
                401,
                ErrorCode::ConnectionTestFailed,
                "SSH 跳板机认证被拒绝，请检查用户名、口令或私钥。",
            ));
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
            ZqlError::internal(format!("绑定本地 SSH 隧道监听端口失败：{e}"))
        })?;
        let local_port = listener
            .local_addr()
            .map_err(|e| ZqlError::internal(format!("读取本地隧道端口失败：{e}")))?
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
                    accepted = listener.accept() => {
                        let Ok((mut inbound, peer)) = accepted else {
                            bg_alive.store(false, Ordering::Release);
                            break;
                        };
                        let h = bg_handle.clone();
                        let alive_ref = bg_alive.clone();
                        let target = dst_host.clone();
                        tokio::spawn(async move {
                            match h
                                .channel_open_direct_tcpip(
                                    target,
                                    dst_port,
                                    peer.ip().to_string(),
                                    u32::from(peer.port()),
                                )
                                .await
                            {
                                Ok(channel) => {
                                    let mut ssh_stream = channel.into_stream();
                                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut ssh_stream).await;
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
        });

        Ok(SshTunnelGuard {
            local_port,
            shutdown,
            alive,
            handle: shared_handle,
        })
    }
}
