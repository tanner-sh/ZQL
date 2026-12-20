//! 只查询发行信息并由用户选择是否打开下载页。
use gpui_kit::{App, PromptLevel, Window};
use serde::Deserialize;
use std::time::Duration;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
#[derive(Deserialize)]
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
fn newer(response: &[u8], current: &str) -> Result<Option<Release>, String> {
    let release: Release = serde_json::from_slice(response).map_err(|_| "无法解析发布信息。")?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let latest = version(&release.tag_name).ok_or("发布版本格式无效。")?;
    if latest <= version(current).ok_or("当前版本格式无效。")? {
        return Ok(None);
    }
    if !valid_url(&release.html_url) {
        return Err("下载页地址无效。".into());
    }
    Ok(Some(release))
}

async fn check(endpoint: &str) -> Result<Option<Release>, String> {
    if !valid_url(endpoint) {
        return Err("请配置有效的 HTTPS 更新地址。".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("ZQL/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "无法初始化更新请求。")?;
    let mut response = client
        .get(endpoint)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| "无法连接发布服务。")?;
    if !response.status().is_success() {
        return Err(format!("发布服务返回 HTTP {}。", response.status()));
    }
    let mut body = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|_| "发布服务响应不完整。")? {
        if body.len() + chunk.len() > 1024 * 1024 {
            return Err("发布信息超过 1 MiB。".into());
        }
        body.extend_from_slice(&chunk);
    }
    newer(&body, CURRENT)
}

pub fn request(window: &mut Window, cx: &mut App, manual: bool) {
    let endpoint = std::env::var("ZQL_UPDATE_URL").unwrap_or_default();
    if endpoint.trim().is_empty() {
        if manual {
            let _answer = window.prompt(
                PromptLevel::Info,
                &format!("ZQL {CURRENT}"),
                Some("尚未配置发布源。可通过 ZQL_UPDATE_URL 指定发行信息的 HTTPS 地址。"),
                &["知道了"],
                cx,
            );
        }
        return;
    }
    let worker = tokio::runtime::Handle::current().spawn(async move { check(&endpoint).await });
    window
        .spawn(cx, async move |cx| {
            let result = worker
                .await
                .unwrap_or_else(|_| Err("检查更新失败。".into()));
            match result {
                Ok(Some(release)) => {
                    let title = format!("发现新版本 ZQL {}", release.tag_name);
                    let detail = format!(
                        "当前版本 {CURRENT}。将在浏览器中打开下载页，安装包需手动安装。\n{}",
                        release.html_url
                    );
                    let Ok(answer) = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Info,
                            &title,
                            Some(&detail),
                            &["稍后再说", "打开下载页"],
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
                        .unwrap_or_else(|| "没有可用的稳定版更新。".into());
                    let _answer = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Info,
                            &format!("ZQL {CURRENT}"),
                            Some(&detail),
                            &["知道了"],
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
    }
}
