//! `HttpWorkbenchClient` implementations of [`AuthApi`], [`SystemApi`], [`PreferencesApi`],
//! and [`EventStreamApi`].

use super::HttpWorkbenchClient;
use super::i18n::ClientMsg;
use super::transport::{HttpMethod, HttpRequestSpec};
use crate::{
    AuthApi, ClientEventStream, ClientFuture, EventStreamApi, PreferencesApi, SystemApi,
    box_client_future,
};
use base64::Engine as _;
use serde::Serialize;
use std::path::PathBuf;
use zql_core::{
    AuthMode, AuthStatus, DbType, DriverComponentState, DriverInstallHandle, DriverInstallRequest,
    DriverRuntimeOverview, ErrorCode, LoginRequest, LoginResult, SystemInfo, UserPreferences,
    WhoAmI, ZqlError, ZqlResult,
};

// ── 1. AuthApi ───────────────────────────────────────────────────────────────

impl AuthApi for HttpWorkbenchClient {
    fn status(&self) -> ClientFuture<'_, ZqlResult<AuthStatus>> {
        let client = self.clone();
        box_client_future(async move {
            let status: AuthStatus = client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/auth/status"))
                .await?;
            if status.authenticated {
                if status.csrf_token.is_some() {
                    client.set_csrf_token(status.csrf_token.clone());
                }
                let is_admin = status.auth_mode == AuthMode::Disabled
                    || status
                        .role
                        .as_deref()
                        .is_some_and(|r| r.eq_ignore_ascii_case("ADMIN"));
                client.set_is_admin(Some(is_admin));
            } else {
                client.set_csrf_token(None);
                client.set_is_admin(if status.auth_mode == AuthMode::Disabled {
                    Some(true)
                } else {
                    None
                });
            }
            Ok(status)
        })
    }

    fn whoami(&self) -> ClientFuture<'_, ZqlResult<WhoAmI>> {
        let client = self.clone();
        box_client_future(async move {
            let whoami: WhoAmI = client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/auth/whoami"))
                .await?;
            client.set_is_admin(if whoami.authenticated {
                Some(
                    whoami
                        .role
                        .as_deref()
                        .is_some_and(|r| r.eq_ignore_ascii_case("ADMIN")),
                )
            } else {
                None
            });
            Ok(whoami)
        })
    }

    fn login(&self, username: String, password: String) -> ClientFuture<'_, ZqlResult<LoginResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/auth/login")
                .json(&LoginRequest { username, password })?;
            let result: LoginResult = client.send_json(spec).await?;
            client.set_csrf_token(Some(result.csrf_token.clone()));
            client.set_is_admin(Some(result.role.eq_ignore_ascii_case("ADMIN")));
            Ok(result)
        })
    }

    fn logout(&self) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(HttpMethod::Post, "/api/auth/logout"))
                .await?;
            client.set_csrf_token(None);
            client.set_is_admin(None);
            Ok(())
        })
    }
}

// ── 2. SystemApi ─────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DriverJarImportBody {
    db_type: DbType,
    file_name: String,
    content_base64: String,
    expected_sha256: Option<String>,
}

impl SystemApi for HttpWorkbenchClient {
    fn info(&self) -> ClientFuture<'_, ZqlResult<SystemInfo>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/system/info"))
                .await
        })
    }

    fn driver_overview(&self) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/system/drivers"))
                .await
        })
    }

    fn install_driver(
        &self,
        db_type: Option<DbType>,
        component: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverInstallHandle>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/system/drivers/install")
                .json(&DriverInstallRequest { db_type, component })?;
            client.send_json(spec).await
        })
    }

    fn import_driver_jar(
        &self,
        db_type: DbType,
        file_name: String,
        bytes: Vec<u8>,
        expected_sha256: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverComponentState>> {
        let client = self.clone();
        box_client_future(async move {
            let body = DriverJarImportBody {
                db_type,
                file_name,
                content_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                expected_sha256,
            };
            let spec =
                HttpRequestSpec::new(HttpMethod::Post, "/api/system/drivers/import").json(&body)?;
            client.send_json(spec).await
        })
    }

    fn import_jre_archive(
        &self,
        file_name: String,
        bytes: Vec<u8>,
        expected_sha256: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/system/drivers/jre/import")
                .query("fileName", file_name)
                .query_opt("expectedSha256", expected_sha256)
                .binary(bytes, "application/octet-stream");
            let _: DriverComponentState = client.send_json(spec).await?;
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/system/drivers"))
                .await
        })
    }

    fn import_jre_directory(
        &self,
        _path: PathBuf,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        box_client_future(async {
            Err(ZqlError::new(
                501,
                ErrorCode::BadRequest,
                ClientMsg::DesktopOnlyJreDirectory.text(),
            ))
        })
    }
}

// ── 9. PreferencesApi ────────────────────────────────────────────────────────

impl PreferencesApi for HttpWorkbenchClient {
    fn load(&self) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/preferences"))
                .await
        })
    }

    fn save(&self, prefs: UserPreferences) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Put, "/api/preferences").json(&prefs)?;
            client.send_json(spec).await
        })
    }
}

// ── 10. EventStreamApi ───────────────────────────────────────────────────────

impl EventStreamApi for HttpWorkbenchClient {
    fn subscribe_operations(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ClientEventStream>> {
        let client = self.clone();
        box_client_future(async move { client.open_operations_stream(conn_id).await })
    }
}
