//! WebView2 Cloudflare 桥接与验证器：
//! - `open_cf_verify_window`：为内置站点（`danbooru` / `aitag`）打开或聚焦 WebView2 验证窗口（支持透传系统/自定义代理，关闭窗口时自动隐藏以保持同一 TLS/Cookie 会话）。
//! - `probe_cf_ready`：轮询检测存活的 `media_cf_{site_id}` 窗口是否已脱离 Cloudflare 质询页面；一旦通过，自动收割 Cookie 与 User-Agent 并隐藏验证窗口。
//! - `webview_fetch_json`：当存活的同源 WebView2 窗口可用时，直接在浏览器上下文内发起 `fetch` 以绕过 TLS 指纹校验。

use super::domain::MediaSite;
use crate::contexts::generation::nai_client::NetConfig;
use crate::kernel::logger::ScopedLogger;
use crate::kernel::{DomainError, Res};
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::oneshot;

static REQ_SEQ: AtomicU64 = AtomicU64::new(1);
static PENDING_BRIDGE: Lazy<Mutex<HashMap<String, oneshot::Sender<Value>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static BRIDGE_CHUNKS: Lazy<Mutex<HashMap<String, Vec<String>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static DOC_TITLES: Lazy<Mutex<HashMap<String, String>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static BRIDGE_INIT_LOCK: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

pub(crate) fn is_same_site_origin(current_url: &str, base_url: &str) -> bool {
    let Ok(cur) = tauri::Url::parse(current_url) else {
        return false;
    };
    let Ok(base) = tauri::Url::parse(base_url) else {
        return false;
    };
    if !matches!(cur.scheme(), "http" | "https") {
        return false;
    }
    let Some(cur_host) = cur.host_str() else {
        return false;
    };
    let Some(base_host) = base.host_str() else {
        return false;
    };
    let normalize = |h: &str| {
        let lower = h.to_lowercase();
        lower.strip_prefix("www.").unwrap_or(&lower).to_string()
    };
    normalize(cur_host) == normalize(base_host)
}

pub(crate) fn is_cf_challenge_url(url: &str) -> bool {
    url.contains("/cdn-cgi/challenge-platform") || url.contains("__cf_chl_")
}

pub(crate) fn is_challenge_or_error_title(title: &str, base_url: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.starts_with("__WB_RES_") || trimmed.starts_with("__WB_PART_") {
        return true;
    }
    let lower = trimmed.to_lowercase();
    if lower.starts_with("站点安全验证")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower == "about:blank"
    {
        return true;
    }
    const BLOCKED_KEYWORDS: &[&str] = &[
        "just a moment",
        "请稍候",
        "attention required",
        "security check",
        "cloudflare",
        "checking your browser",
        "verify you are human",
        "verifying you are human",
        "ddos-guard",
        "无法访问此页面",
        "无法访问",
        "can't be reached",
        "can’t be reached",
        "403 forbidden",
        "503 service",
        "502 bad gateway",
        "privacy error",
        "隐私设置错误",
    ];
    if BLOCKED_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        return true;
    }
    if let Ok(base) = tauri::Url::parse(base_url) {
        if let Some(host) = base.host_str() {
            let host_lower = host.to_lowercase();
            let host_bare = host_lower.strip_prefix("www.").unwrap_or(&host_lower);
            if lower == host_lower || lower == host_bare {
                return true;
            }
        }
    }
    false
}

pub const DEFAULT_BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
/// Danbooru REST API (`.json`) 在无 `cf_clearance` 时会对伪装成桌面浏览器的 `Mozilla/5.0` User-Agent
/// 强制下发 Cloudflare 403 Challenge，但对标准 API 客户端 User-Agent 直接放行 200 JSON。
pub const DANBOORU_API_UA: &str = "MoYanWorkbench/1.0";

pub fn cf_window_label(site_id: &str) -> String {
    let clean: String = site_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("media_cf_{clean}")
}

pub fn complete_bridge_request(req_id: &str, payload: Value) {
    if let Some(tx) = PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(req_id)
    {
        let _ = tx.send(payload);
    }
}

/// 初始化注入脚本：监听主进程发来的 `wb-media-eval` 事件，在 WebView2 页面内执行并回传结果。
const BRIDGE_INIT_SCRIPT: &str = r##"
(function() {
  if (window.__WB_MEDIA_BRIDGE_INSTALLED__) return;
  window.__WB_MEDIA_BRIDGE_INSTALLED__ = true;

  function isChallengePage() {
    var title = (document.title || "").toLowerCase();
    if (
      title.indexOf("just a moment") !== -1 ||
      title.indexOf("请稍候") !== -1 ||
      title.indexOf("attention required") !== -1 ||
      title.indexOf("security check") !== -1
    ) {
      return true;
    }
    if (window._cf_chl_opt) return true;
    if (document.querySelector('#challenge-running, #challenge-stage, #cf-challenge-running, .cf-browser-verification, iframe[src*="challenges.cloudflare.com"]')) {
      return true;
    }
    return false;
  }

  window.__WB_PROBE_CF__ = function() {
    var ready = document.readyState === "interactive" || document.readyState === "complete";
    var ch = isChallengePage();
    var href = String(location.href || "");
    var validHost = href.indexOf("http://") === 0 || href.indexOf("https://") === 0;
    return {
      ready: Boolean(ready && validHost && !ch),
      challenge: Boolean(ch),
      title: String(document.title || ""),
      href: href,
      ua: String(navigator.userAgent || ""),
      cookie: String(document.cookie || "")
    };
  };
})();
"##;

/// 检查指定站点的 WebView2 桥接窗口是否已在内存中存活。
pub fn has_cf_window(app: &AppHandle, site_id: &str) -> bool {
    let label = cf_window_label(site_id);
    app.get_webview_window(&label).is_some()
}

/// 打开或重新聚焦内置站点的 Cloudflare 验证窗口。
pub fn open_cf_verify_window(
    app: &AppHandle,
    site: &MediaSite,
    net: &NetConfig,
) -> Res<WebviewWindow> {
    build_cf_verify_window(app, site, net, true)
}

fn build_cf_verify_window(
    app: &AppHandle,
    site: &MediaSite,
    net: &NetConfig,
    visible: bool,
) -> Res<WebviewWindow> {
    let label = cf_window_label(&site.id);
    let target_url: tauri::Url = site
        .base_url
        .parse()
        .map_err(|e| DomainError::bad(format!("站点地址无效 {}：{e}", site.base_url)))?;

    if let Some(win) = app.get_webview_window(&label) {
        if visible {
            let was_visible = win.is_visible().unwrap_or(false);
            if !was_visible {
                // 切换 VPN 节点或会话失效后重新打开隐藏窗口时，强制重新导航以在新网络出口下触发真实检测/刷新会话
                DOC_TITLES
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&label);
                let _ = win.eval("window.__WB_RELOADING__ = true;");
                let _ = win.navigate(target_url);
            }
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
        return Ok(win);
    }

    // 为验证窗口分配独立的 WebView2 data_directory，避免与主窗口共享同一 data_directory 时
    // 因 custom proxy 参数或 Environment Options 不一致触发 WebView2 HRESULT 0x8007139F。
    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(target_url))
        .title(format!("站点安全验证 · {}（通过后自动收起）", site.name))
        .inner_size(920.0, 680.0)
        .min_inner_size(640.0, 480.0)
        .center()
        .visible(visible)
        .focused(visible)
        .user_agent(DEFAULT_BROWSER_UA)
        .initialization_script(BRIDGE_INIT_SCRIPT);

    let use_custom_proxy = net.mode == "custom" && !net.proxy_url.trim().is_empty();
    let use_no_proxy = net.mode == "none";
    if let Ok(base_dir) = app.path().app_local_data_dir() {
        let mut dir_key = format!("cf_verify_{}", site.id);
        if use_custom_proxy {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            net.proxy_url.trim().hash(&mut hasher);
            dir_key = format!("cf_verify_{}_p_{:x}", site.id, hasher.finish());
        } else if use_no_proxy {
            dir_key = format!("cf_verify_{}_direct", site.id);
        }
        let verify_dir = base_dir.join("media_verify").join(dir_key);
        let _ = std::fs::create_dir_all(&verify_dir);
        builder = builder.data_directory(verify_dir);
    }

    if use_custom_proxy {
        let raw_proxy = net.proxy_url.trim();
        let lower = raw_proxy.to_lowercase();
        let proxy_str = if lower.starts_with("socks5h://") {
            format!("socks5://{}", &raw_proxy["socks5h://".len()..])
        } else if lower.starts_with("socks://") {
            format!("socks5://{}", &raw_proxy["socks://".len()..])
        } else if lower.starts_with("https://") {
            format!("http://{}", &raw_proxy["https://".len()..])
        } else if raw_proxy.contains("://") {
            raw_proxy.to_string()
        } else {
            format!("http://{raw_proxy}")
        };
        if let Ok(proxy_url) = proxy_str.parse::<tauri::Url>() {
            if matches!(proxy_url.scheme(), "http" | "socks5") && proxy_url.port().is_some() {
                builder = builder.proxy_url(proxy_url);
            }
        }
    } else if use_no_proxy {
        builder = builder.additional_browser_args("--no-proxy-server");
    }

    let label_for_title = label.clone();
    builder = builder.on_document_title_changed(move |_win, doc_title| {
            if let Some(rest) = doc_title.strip_prefix("__WB_PART_") {
                // 分片格式：__WB_PART_{req_id}_{idx}_{total}__:{chunk}
                if let Some((meta, chunk_str)) = rest.split_once("__:") {
                    let parts: Vec<&str> = meta.rsplitn(3, '_').collect();
                    if parts.len() == 3 {
                        let total = parts[0].parse::<usize>().unwrap_or(0);
                        let idx = parts[1].parse::<usize>().unwrap_or(0);
                        let req_id = parts[2];
                        if total > 0 && idx < total {
                            let mut guard = BRIDGE_CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
                            let slots = guard
                                .entry(req_id.to_string())
                                .or_insert_with(|| vec![String::new(); total]);
                            if slots.len() == total {
                                slots[idx] = chunk_str.to_string();
                                if slots.iter().all(|s| !s.is_empty()) {
                                    let joined = slots.join("");
                                    guard.remove(req_id);
                                    drop(guard);
                                    if let Ok(decoded_bytes) = base64_decode_utf8(&joined) {
                                        if let Ok(val) =
                                            serde_json::from_str::<Value>(&decoded_bytes)
                                        {
                                            complete_bridge_request(req_id, val["res"].clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                return;
            }
            if let Some(rest) = doc_title.strip_prefix("__WB_RES_") {
                if let Some((req_id, payload_str)) = rest.split_once("__:") {
                    if payload_str == "ERR" {
                        complete_bridge_request(
                            req_id,
                            json!({ "status": 0, "body": "encode error" }),
                        );
                    } else if let Ok(decoded_bytes) = base64_decode_utf8(payload_str) {
                        if let Ok(val) = serde_json::from_str::<Value>(&decoded_bytes) {
                            complete_bridge_request(req_id, val["res"].clone());
                        }
                    }
                }
                return;
            }
            DOC_TITLES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(label_for_title.clone(), doc_title);
        });

    let win = builder
        .build()
        .map_err(|e| DomainError::internal(format!("无法打开验证窗口：{e}")))?;

    // 用户点击窗口关闭按钮时改为隐藏窗口，保留 WebView2 TLS 会话与 Cookie
    let win_clone = win.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = win_clone.hide();
        }
    });

    Ok(win)
}

/// 隐藏指定站点的 Cloudflare 验证窗口。
pub fn hide_cf_verify_window(app: &AppHandle, site_id: &str) {
    let label = cf_window_label(site_id);
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.hide();
    }
}

/// 从存活的验证窗口收割目标站点 Cookie（包括 HttpOnly 的 `cf_clearance`）。
pub fn harvest_cf_cookies(app: &AppHandle, site: &MediaSite) -> Option<String> {
    let label = cf_window_label(&site.id);
    let win = app.get_webview_window(&label)?;
    let url: tauri::Url = site.base_url.parse().ok()?;
    let cookies = win.cookies_for_url(url).ok()?;
    if cookies.is_empty() {
        return None;
    }
    let mut pairs: Vec<String> = Vec::new();
    for c in cookies {
        let name = c.name().trim();
        let val = c.value().trim();
        if !name.is_empty() {
            pairs.push(format!("{name}={val}"));
        }
    }
    if pairs.is_empty() {
        None
    } else {
        Some(pairs.join("; "))
    }
}

/// 返回验证窗口使用的 User-Agent。
pub fn harvest_user_agent(site: &MediaSite) -> String {
    if !site.user_agent.trim().is_empty() {
        site.user_agent.trim().to_string()
    } else {
        DEFAULT_BROWSER_UA.to_string()
    }
}

/// 在验证窗口内执行轻量 DOM 探针，确认页面已完成加载且当前 DOM 中不存在 Cloudflare 质询元素。
/// 用于应对“WebView2 因真实浏览器 TLS 指纹被 CF 直接放行、没有 `cf_clearance` Cookie”或“同标题重载后未再次触发 `on_document_title_changed`”的场景。
async fn probe_dom_ready(win: &WebviewWindow) -> Option<(bool, String)> {
    let req_id = next_bridge_req_id();
    let req_id_json = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());

    let (tx, rx) = oneshot::channel::<Value>();
    PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(req_id.clone(), tx);

    let js = format!(
        r##"(function() {{
          var rid = {req_id_json};
          var origTitle = window.__WB_ORIG_TITLE__ || document.title || "";
          if (origTitle.indexOf("__WB_") === 0) origTitle = "";
          if (origTitle) window.__WB_ORIG_TITLE__ = origTitle;
          var res;
          if (window.__WB_RELOADING__) {{
            res = {{ ready: false, title: "" }};
          }} else if (typeof window.__WB_PROBE_CF__ === "function") {{
            res = window.__WB_PROBE_CF__();
          }} else {{
            var ready = document.readyState === "interactive" || document.readyState === "complete";
            var t = String(document.title || "").toLowerCase();
            var ch = Boolean(
              window._cf_chl_opt ||
              document.querySelector('#challenge-running, #challenge-stage, #cf-challenge-running, .cf-browser-verification, iframe[src*="challenges.cloudflare.com"]') ||
              t.indexOf("just a moment") !== -1 ||
              t.indexOf("请稍候") !== -1 ||
              t.indexOf("attention required") !== -1 ||
              t.indexOf("security check") !== -1
            );
            res = {{ ready: Boolean(ready && !ch), title: String(document.title || "") }};
          }}
          try {{
            var payload = JSON.stringify({{ id: rid, res: res }});
            var b64 = btoa(unescape(encodeURIComponent(payload)));
            document.title = "__WB_RES_" + rid + "__:" + b64;
            setTimeout(function() {{ try {{ if (origTitle) document.title = origTitle; }} catch(e){{}} }}, 15);
          }} catch (err) {{
            document.title = "__WB_RES_" + rid + "__:ERR";
          }}
        }})();"##
    );

    if win.eval(&js).is_err() {
        PENDING_BRIDGE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&req_id);
        return None;
    }

    let parsed = tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .ok()
        .and_then(|r| r.ok());
    PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&req_id);

    let val = parsed?;
    let ready = val["ready"].as_bool().unwrap_or(false);
    let title = val["title"].as_str().unwrap_or("").to_string();
    Some((ready, title))
}

/// 在验证窗口内检测是否已脱离 Cloudflare 质询页。
/// 注意：外部站点没有 `window.__TAURI_INTERNALS__`，因此结合 `win.url()`、`DOC_TITLES`、`cookies_for_url` 与 DOM 探针判断最可靠。
pub async fn probe_cf_ready(app: &AppHandle, site: &MediaSite) -> Value {
    let label = cf_window_label(&site.id);
    let Some(win) = app.get_webview_window(&label) else {
        return json!({
            "windowOpen": false,
            "verified": false,
            "hasClearance": site.cookie.contains("cf_clearance="),
        });
    };

    let visible = win.is_visible().unwrap_or(false);
    let doc_title = DOC_TITLES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&label)
        .cloned()
        .unwrap_or_default();
    let title = if !doc_title.is_empty() {
        doc_title.clone()
    } else {
        win.title().unwrap_or_default()
    };
    let current_url = win.url().map(|u| u.to_string()).unwrap_or_default();
    let cookie_header = harvest_cf_cookies(app, site).unwrap_or_default();
    let has_clearance = cookie_header.contains("cf_clearance=");

    let url_on_site = is_same_site_origin(&current_url, &site.base_url);
    let not_cf_challenge_url = !is_cf_challenge_url(&current_url);

    // 判断是否已在窗口内脱离 Cloudflare 质询页：
    // 1) 若已有有效站点标题且持有 cf_clearance，直接判定通过；
    // 2) 若 WebView2 因使用真实浏览器 TLS 指纹未被 CF 下发质询（无 cf_clearance Cookie），
    //    或同标题重载后尚未触发 on_document_title_changed，则通过 DOM 探针确认页面已就绪且无 CF 质询元素。
    let mut effective_title = title;
    let mut verified = false;
    if url_on_site && not_cf_challenge_url {
        let doc_title_valid = !doc_title.trim().is_empty()
            && !is_challenge_or_error_title(&doc_title, &site.base_url);
        if doc_title_valid && has_clearance {
            verified = true;
        } else if doc_title_valid || doc_title.trim().is_empty() {
            if let Some((dom_ready, dom_title)) = probe_dom_ready(&win).await {
                if !dom_title.trim().is_empty()
                    && !dom_title.starts_with("__WB_")
                    && !is_challenge_or_error_title(&dom_title, &site.base_url)
                {
                    DOC_TITLES
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(label.clone(), dom_title.clone());
                    effective_title = dom_title;
                }
                if dom_ready
                    && !effective_title.trim().is_empty()
                    && !is_challenge_or_error_title(&effective_title, &site.base_url)
                {
                    verified = true;
                }
            }
        }
    }

    json!({
        "windowOpen": visible,
        "verified": verified,
        "hasClearance": has_clearance,
        "cookie": cookie_header,
        "userAgent": harvest_user_agent(site),
        "title": effective_title,
        "url": current_url,
    })
}

/// 等待一小段时间用于桥接超时控制。
pub async fn wait_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

pub fn next_bridge_req_id() -> String {
    let seq = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("mreq_{seq}")
}

/// 在验证窗口内执行 JS 发起同源 `fetch` 请求，并通过同源 `/__wb_bridge_cb__` 拦截（以及 `wb.localhost` / `document.title` 分片兜底）回传给 Rust。
pub async fn webview_fetch_json(
    app: &AppHandle,
    site: &MediaSite,
    net: &NetConfig,
    url: &str,
    log: Option<&ScopedLogger>,
) -> Option<Res<Value>> {
    let label = cf_window_label(&site.id);

    let is_win_ready = |w: &WebviewWindow| -> bool {
        let current_url = w.url().map(|u| u.to_string()).unwrap_or_default();
        let doc_title = DOC_TITLES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&label)
            .cloned()
            .unwrap_or_default();
        let has_clearance = harvest_cf_cookies(app, site)
            .map(|c| c.contains("cf_clearance="))
            .unwrap_or(false);
        is_same_site_origin(&current_url, &site.base_url)
            && !is_cf_challenge_url(&current_url)
            && (has_clearance || !is_challenge_or_error_title(&doc_title, &site.base_url))
    };

    // 应用重启后若桥接窗口尚未创建，仅在初始化预热阶段持锁，避免并发重复建窗；
    // 窗口就绪后立即释放锁，允许多个同源 fetch() 并发执行。
    let win = if let Some(existing) = app.get_webview_window(&label) {
        existing
    } else {
        let _init_guard = BRIDGE_INIT_LOCK.lock().await;
        if let Some(existing) = app.get_webview_window(&label) {
            existing
        } else {
            if let Some(l) = log {
                l.info(
                    "bridge.lazy_warmup",
                    json!({ "siteId": site.id, "label": label }),
                );
            }
            let Ok(created) = build_cf_verify_window(app, site, net, false) else {
                return None;
            };
            for _ in 0..25 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if is_win_ready(&created) {
                    break;
                }
            }
            created
        }
    };

    if !is_win_ready(&win) {
        let current_url = win.url().map(|u| u.to_string()).unwrap_or_default();
        let doc_title = DOC_TITLES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&label)
            .cloned()
            .unwrap_or_default();
        if let Some(l) = log {
            l.debug(
                "bridge.not_ready",
                json!({
                    "siteId": site.id,
                    "currentUrl": current_url,
                    "docTitle": doc_title,
                }),
            );
        }
        return None;
    }

    let req_id = next_bridge_req_id();
    let req_id_json = serde_json::to_string(&req_id).unwrap_or_else(|_| "\"\"".to_string());
    let url_json = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".to_string());

    let (tx, rx) = oneshot::channel::<Value>();
    PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(req_id.clone(), tx);

    let js = format!(
        r##"(function() {{
          var rid = {req_id_json};
          var target = {url_json};
          var origTitle = window.__WB_ORIG_TITLE__ || document.title || "Danbooru";
          if (origTitle.indexOf("__WB_") === 0) origTitle = "Danbooru";
          window.__WB_ORIG_TITLE__ = origTitle;

          function enqueueTitleSend(task) {{
            if (!window.__WB_TITLE_QUEUE__) {{
              window.__WB_TITLE_QUEUE__ = [];
              window.__WB_TITLE_BUSY__ = false;
            }}
            window.__WB_TITLE_QUEUE__.push(task);
            if (window.__WB_TITLE_BUSY__) return;
            window.__WB_TITLE_BUSY__ = true;
            function drain() {{
              var next = window.__WB_TITLE_QUEUE__.shift();
              if (!next) {{
                window.__WB_TITLE_BUSY__ = false;
                setTimeout(function() {{
                  if (!window.__WB_TITLE_BUSY__) {{
                    try {{ document.title = origTitle; }} catch(e){{}}
                  }}
                }}, 15);
                return;
              }}
              next(drain);
            }}
            drain();
          }}

          function sendViaTitleChunks(resObj) {{
            enqueueTitleSend(function(done) {{
              try {{
                var payload = JSON.stringify({{ id: rid, res: resObj }});
                var b64 = btoa(unescape(encodeURIComponent(payload)));
                var chunkSize = 16000;
                if (b64.length <= chunkSize) {{
                  document.title = "__WB_RES_" + rid + "__:" + b64;
                  setTimeout(done, 2);
                  return;
                }}
                var total = Math.max(1, Math.ceil(b64.length / chunkSize));
                var i = 0;
                function nextChunk() {{
                  if (i >= total) {{
                    setTimeout(done, 2);
                    return;
                  }}
                  var part = b64.slice(i * chunkSize, (i + 1) * chunkSize);
                  document.title = "__WB_PART_" + rid + "_" + i + "_" + total + "__:" + part;
                  i++;
                  setTimeout(nextChunk, 2);
                }}
                nextChunk();
              }} catch (err) {{
                document.title = "__WB_RES_" + rid + "__:ERR";
                setTimeout(done, 2);
              }}
            }});
          }}

          fetch(target, {{ credentials: "include", headers: {{ "Accept": "application/json, text/plain, */*" }} }})
            .then(function(r) {{
              return r.text().then(function(t) {{
                return {{ ok: r.ok, status: r.status, ct: r.headers.get("content-type") || "", body: t }};
              }});
            }})
            .catch(function(e) {{
              return {{ ok: false, status: 0, ct: "", body: String(e || "fetch error") }};
            }})
            .then(function(res) {{
              // 通过短分片 document.title 通道回传给 Rust（不发起任何网络请求，零 404 噪声，不受目标站点 CSP 限制）
              sendViaTitleChunks(res);
            }});
        }})();"##
    );

    if let Err(e) = win.eval(&js) {
        if let Some(l) = log {
            l.warn(
                "bridge.eval_err",
                json!({ "siteId": site.id, "reqId": req_id, "err": e.to_string() }),
            );
        }
        PENDING_BRIDGE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&req_id);
        return None;
    }

    let parsed_res = tokio::time::timeout(Duration::from_secs(15), rx)
        .await
        .ok()
        .and_then(|r| r.ok());
    PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&req_id);
    BRIDGE_CHUNKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&req_id);

    if parsed_res.is_none() {
        if let Some(l) = log {
            l.warn(
                "bridge.timeout",
                json!({ "siteId": site.id, "reqId": req_id, "url": url }),
            );
        }
    }

    let _ = net;
    let res = parsed_res?;
    let status = res["status"].as_u64().unwrap_or(0) as u16;
    let ct = res["ct"].as_str().unwrap_or("").to_lowercase();
    let body = res["body"].as_str().unwrap_or("");

    if status == 0 {
        return None;
    }

    if super::service::is_cf_challenge_response(status, &ct, body) {
        return Some(Err(DomainError::new(
            format!(
                "{}{} 触发了 Cloudflare 安全验证，请在验证窗口完成验证后自动继续",
                super::service::CF_CHALLENGE_PREFIX,
                site.name
            ),
            403,
        )));
    }

    if status >= 400 {
        return Some(Err(DomainError::new(
            format!("{} 请求失败 (HTTP {status})", site.name),
            status,
        )));
    }

    match serde_json::from_str::<Value>(body) {
        Ok(json_val) => Some(Ok(json_val)),
        Err(_) => {
            if super::service::is_cf_challenge_response(200, &ct, body) {
                Some(Err(DomainError::new(
                    format!(
                        "{}{} 返回了安全验证页面，请完成验证后自动继续",
                        super::service::CF_CHALLENGE_PREFIX,
                        site.name
                    ),
                    403,
                )))
            } else {
                Some(Err(DomainError::bad(format!(
                    "{} 返回的数据不是有效的 JSON",
                    site.name
                ))))
            }
        }
    }
}

fn base64_decode_utf8(input: &str) -> Result<String, ()> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(input.trim())
        .map_err(|_| ())?;
    String::from_utf8(bytes).map_err(|_| ())
}

/// 监听一次前端事件（保留给同源页面桥接使用）。
pub async fn eval_with_event(
    app: &AppHandle,
    win: &WebviewWindow,
    js_body: &str,
    timeout_ms: u64,
) -> Option<Value> {
    let req_id = next_bridge_req_id();
    let (tx, rx) = oneshot::channel::<Value>();
    PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(req_id.clone(), tx);

    let event_name = format!("wb-media-bridge-{req_id}");
    let req_id_clone = req_id.clone();
    let listener_id = app.listen(event_name, move |ev| {
        if let Ok(val) = serde_json::from_str::<Value>(ev.payload()) {
            complete_bridge_request(&req_id_clone, val);
        }
    });

    if win.eval(js_body).is_err() {
        app.unlisten(listener_id);
        PENDING_BRIDGE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&req_id);
        return None;
    }

    let out = tokio::time::timeout(Duration::from_millis(timeout_ms), rx)
        .await
        .ok()
        .and_then(|r| r.ok());
    app.unlisten(listener_id);
    PENDING_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&req_id);
    out
}
