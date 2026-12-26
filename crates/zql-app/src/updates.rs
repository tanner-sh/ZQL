//! 只查询发行信息并由用户选择是否打开下载页。
use crate::i18n::{self, AppMsg};
use gpui_kit::{App, PromptLevel, Window};
use serde::Deserialize;
use std::time::Duration;
use zql_core::i18n::{Locale, current_locale};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}
fn version(s: &str) -> Option<[u64; 3]> {
    let clean = s
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut parts = clean.split('.');
    let output = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(output)
}
fn valid_url(raw: &str) -> bool {
    reqwest::Url::parse(raw).is_ok_and(|u| {
        u.scheme() == "https" && u.has_host() && u.username().is_empty() && u.password().is_none()
    })
}
fn newer_for(response: &[u8], current: &str, locale: Locale) -> Result<Option<Release>, String> {
    let release: Release =
        serde_json::from_slice(response).map_err(|_| AppMsg::UpdateParseFailed.get(locale))?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let latest =
        version(&release.tag_name).ok_or(AppMsg::UpdateInvalidReleaseVersion.get(locale))?;
    if latest <= version(current).ok_or(AppMsg::UpdateInvalidCurrentVersion.get(locale))? {
        return Ok(None);
    }
    if !valid_url(&release.html_url) {
        return Err(AppMsg::UpdateInvalidDownloadUrl.get(locale).into());
    }
    Ok(Some(release))
}

#[cfg(test)]
fn newer(response: &[u8], current: &str) -> Result<Option<Release>, String> {
    newer_for(response, current, current_locale())
}

async fn check(endpoint: &str, locale: Locale) -> Result<Option<Release>, String> {
    if !valid_url(endpoint) {
        return Err(AppMsg::UpdateInvalidEndpoint.get(locale).into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("ZQL/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| AppMsg::UpdateInitRequestFailed.get(locale))?;
    let mut response = client
        .get(endpoint)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| AppMsg::UpdateConnectFailed.get(locale))?;
    if !response.status().is_success() {
        return Err(i18n::format_update_http_status(response.status(), locale));
    }
    let mut body = vec![];
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| AppMsg::UpdateIncompleteResponse.get(locale))?
    {
        if body.len() + chunk.len() > 1024 * 1024 {
            return Err(AppMsg::UpdatePayloadTooLarge.get(locale).into());
        }
        body.extend_from_slice(&chunk);
    }
    newer_for(&body, CURRENT, locale)
}

/// Returns `true` when an update check should proceed: manual requests always run,
/// while automatic startup checks honor the user's `auto_check_updates` preference (P2-9).
#[allow(dead_code)]
pub fn should_run_update_check(manual: bool, auto_check_updates: bool) -> bool {
    manual || auto_check_updates
}

#[allow(dead_code)]
pub fn request_with_preference(
    window: &mut Window,
    cx: &mut App,
    manual: bool,
    auto_check_updates: bool,
) {
    if !should_run_update_check(manual, auto_check_updates) {
        return;
    }
    request(window, cx, manual);
}

pub fn request(window: &mut Window, cx: &mut App, manual: bool) {
    let locale = current_locale();
    let endpoint = std::env::var("ZQL_UPDATE_URL").unwrap_or_default();
    if endpoint.trim().is_empty() {
        if manual {
            let _answer = window.prompt(
                PromptLevel::Info,
                &format!("ZQL {CURRENT}"),
                Some(AppMsg::UpdateSourceUnconfigured.get(locale)),
                &[AppMsg::UpdateButtonAck.get(locale)],
                cx,
            );
        }
        return;
    }
    let Ok(rt_handle) = tokio::runtime::Handle::try_current() else {
        if manual {
            let _answer = window.prompt(
                PromptLevel::Info,
                &format!("ZQL {CURRENT}"),
                Some(AppMsg::UpdateInitRequestFailed.get(locale)),
                &[AppMsg::UpdateButtonAck.get(locale)],
                cx,
            );
        }
        return;
    };
    let worker = rt_handle.spawn(async move { check(&endpoint, locale).await });
    window
        .spawn(cx, async move |cx| {
            let prompt_locale = current_locale();
            let result = worker
                .await
                .unwrap_or_else(|_| Err(AppMsg::UpdateCheckFailed.get(prompt_locale).into()));
            match result {
                Ok(Some(release)) => {
                    let title =
                        i18n::format_update_new_version_title(&release.tag_name, prompt_locale);
                    let detail = i18n::format_update_new_version_detail(
                        CURRENT,
                        &release.html_url,
                        prompt_locale,
                    );
                    let Ok(answer) = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Info,
                            &title,
                            Some(&detail),
                            &[
                                AppMsg::UpdateButtonLater.get(prompt_locale),
                                AppMsg::UpdateButtonOpenDownload.get(prompt_locale),
                            ],
                            cx,
                        )
                    }) else {
                        return;
                    };
                    if let Ok(1) = answer.await {
                        let _ = cx.update(|_, cx| cx.open_url(&release.html_url));
                    }
                }
                other if manual => {
                    let detail = other
                        .err()
                        .unwrap_or_else(|| AppMsg::UpdateNoneAvailable.get(prompt_locale).into());
                    let _answer = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Info,
                            &format!("ZQL {CURRENT}"),
                            Some(&detail),
                            &[AppMsg::UpdateButtonAck.get(prompt_locale)],
                            cx,
                        )
                    });
                }
                _ => {}
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn checks_numeric_releases_and_limits_browser_links() {
        let payload = |tag: &str, url: &str, draft: bool, pre: bool| {
            serde_json::to_vec(
                &serde_json::json!({"tag_name":tag,"html_url":url,"draft":draft,"prerelease":pre}),
            )
            .unwrap()
        };
        let good = "https://example.org/download";
        assert!(
            newer(&payload("v0.10.0", good, false, false), "0.9.0")
                .unwrap()
                .is_some()
        );
        for (tag, draft, pre) in [
            ("1.2.3", false, false),
            ("1.3.0", true, false),
            ("1.4.0-rc.1", false, true),
        ] {
            assert!(
                newer(&payload(tag, good, draft, pre), "1.2.3")
                    .unwrap()
                    .is_none()
            );
        }
        for url in [
            "file:///tmp/foo",
            "http://example.org",
            "https://user@example.org/",
        ] {
            assert!(newer(&payload("v2.0.0", url, false, false), "1.0.0").is_err());
        }
        assert!(newer(b"{}", "1.0.0").is_err());

        // Verify trilingual error formatting & English zero-CJK invariant
        for &loc in Locale::ALL {
            let err_parse = newer_for(b"{}", "1.0.0", loc).unwrap_err();
            let err_url = newer_for(
                &payload("v2.0.0", "http://example.org", false, false),
                "1.0.0",
                loc,
            )
            .unwrap_err();
            assert!(!err_parse.is_empty());
            assert!(!err_url.is_empty());
            if loc == Locale::En {
                assert!(!contains_cjk(&err_parse), "{err_parse}");
                assert!(!contains_cjk(&err_url), "{err_url}");
            }
        }
    }

    #[test]
    fn update_check_gate_respects_auto_check_preference_for_startup_only() {
        assert!(!should_run_update_check(false, false));
        assert!(should_run_update_check(false, true));
        assert!(should_run_update_check(true, false));
        assert!(should_run_update_check(true, true));
    }
}
