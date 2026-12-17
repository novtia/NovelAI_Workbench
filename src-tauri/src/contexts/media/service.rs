//! 媒体导航应用服务：
//! - 管理站点配置（内置 Danbooru / AI TAG + 用户自定义网页卡片 `webpage`）。
//! - 抓取并标准化 Danbooru 与 AI TAG 的作品列表与详情（遇到 Cloudflare 403/503 质询时返回 `CF_CHALLENGE` 标识，触发前端自动弹窗过盾与轮询恢复）。
//! - 提供远程媒体图片代理下载（用于图库收藏夹一键导入与缩略图/原图受保护防盗链加载）。

use super::bridge::{
    harvest_cf_cookies, harvest_user_agent, hide_cf_verify_window,
    open_cf_verify_window, probe_cf_ready, webview_fetch_json, DANBOORU_API_UA,
    DEFAULT_BROWSER_UA,
};
use super::domain::{
    MediaArtist, MediaPost, MediaPostPage, MediaSite, MediaTagItem, MediaTagSuggestion, KIND_AITAG,
    KIND_DANBOORU, KIND_WEBPAGE, SITE_AITAG_ID, SITE_DANBOORU_ID,
};
use super::storage::MediaSiteStore;
use crate::contexts::gallery::rules::extract_artists;
use crate::contexts::generation::nai_client::{describe_err, NetConfig};
use crate::contexts::settings::application::SettingsService;
use crate::kernel::logger::{AppLogger, ScopedLogger};
use crate::kernel::{DomainError, Res};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tauri::AppHandle;

pub const CF_CHALLENGE_PREFIX: &str = "CF_CHALLENGE:";

const AITAG_SENSITIVE_POLICY: &str = "260902a";
const DEFAULT_AITAG_ASSET_BASE: &str = "https://ai-img.10118899.xyz/";
const PROXY_CACHE_MAX_ITEMS: usize = 160;
const PROXY_CACHE_MAX_BYTES: usize = 48 * 1024 * 1024;
const PROXY_CACHE_MAX_SINGLE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct ProxyImageCache {
    map: HashMap<String, (Vec<u8>, String)>,
    order: VecDeque<String>,
    total_bytes: usize,
}

impl ProxyImageCache {
    fn get(&self, key: &str) -> Option<(Vec<u8>, String)> {
        self.map.get(key).cloned()
    }

    fn insert(&mut self, key: String, bytes: Vec<u8>, content_type: String) {
        let len = bytes.len();
        if len == 0 || len > PROXY_CACHE_MAX_SINGLE_BYTES {
            return;
        }
        if let Some((old, _)) = self.map.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
            self.order.retain(|k| k != &key);
        }
        while (self.map.len() >= PROXY_CACHE_MAX_ITEMS
            || self.total_bytes.saturating_add(len) > PROXY_CACHE_MAX_BYTES)
            && !self.order.is_empty()
        {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((removed, _)) = self.map.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.len());
                }
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.order.push_back(key.clone());
        self.map.insert(key, (bytes, content_type));
    }
}

pub struct MediaService {
    pub store: Arc<MediaSiteStore>,
    settings: Arc<SettingsService>,
    log: ScopedLogger,
    aitag_asset_base: RwLock<String>,
    aitag_config_loaded: AtomicBool,
    aitag_work_cache: RwLock<HashMap<String, Value>>,
    client_cache: RwLock<HashMap<(String, String, u64, String, u64), reqwest::Client>>,
    cf_bridge_preferred: RwLock<HashSet<String>>,
    proxy_cache: RwLock<ProxyImageCache>,
}

impl MediaService {
    pub fn new(store_path: PathBuf, settings: Arc<SettingsService>, logger: Arc<AppLogger>) -> Self {
        MediaService {
            store: Arc::new(MediaSiteStore::new(store_path)),
            settings,
            log: logger.scoped("media"),
            aitag_asset_base: RwLock::new(DEFAULT_AITAG_ASSET_BASE.to_string()),
            aitag_config_loaded: AtomicBool::new(false),
            aitag_work_cache: RwLock::new(HashMap::new()),
            client_cache: RwLock::new(HashMap::new()),
            cf_bridge_preferred: RwLock::new(HashSet::new()),
            proxy_cache: RwLock::new(ProxyImageCache::default()),
        }
    }

    pub fn net_config(&self) -> NetConfig {
        NetConfig {
            mode: self
                .settings
                .value("network", "proxyMode")
                .as_str()
                .unwrap_or("system")
                .to_string(),
            proxy_url: self
                .settings
                .value("network", "proxyUrl")
                .as_str()
                .unwrap_or("")
                .to_string(),
            connect_timeout: self
                .settings
                .value_f64("network", "connectTimeoutSec", 10.0),
        }
    }

    fn build_client(
        &self,
        site: &MediaSite,
        timeout_sec: u64,
        has_clearance: bool,
    ) -> Res<reqwest::Client> {
        let cfg = self.net_config();
        let ua = if site.kind == KIND_DANBOORU && !has_clearance {
            DANBOORU_API_UA.to_string()
        } else if !site.user_agent.trim().is_empty() {
            site.user_agent.trim().to_string()
        } else {
            DEFAULT_BROWSER_UA.to_string()
        };

        let effective_timeout = timeout_sec.max(5);
        let connect_ms = (cfg.connect_timeout.clamp(2.0, 60.0) * 1000.0).round() as u64;
        let cache_key = (
            cfg.mode.clone(),
            cfg.proxy_url.trim().to_string(),
            connect_ms,
            ua.clone(),
            effective_timeout,
        );

        if let Some(existing) = self
            .client_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
            .cloned()
        {
            return Ok(existing);
        }

        let mut builder = reqwest::Client::builder()
            .user_agent(ua)
            .timeout(Duration::from_secs(effective_timeout))
            .connect_timeout(Duration::from_millis(connect_ms))
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30));

        match cfg.mode.as_str() {
            "none" => {
                builder = builder.no_proxy();
            }
            "custom" => {
                let raw = cfg.proxy_url.trim();
                if !raw.is_empty() {
                    let url = if raw.contains("://") {
                        raw.to_string()
                    } else {
                        format!("http://{raw}")
                    };
                    if let Ok(proxy) = reqwest::Proxy::all(&url) {
                        builder = builder.proxy(proxy);
                    }
                }
            }
            _ => {}
        }

        let client = builder
            .build()
            .map_err(|e| DomainError::internal(format!("创建网络客户端失败：{e}")))?;

        let mut cache = self
            .client_cache
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if cache.len() > 16 {
            cache.clear();
        }
        cache.insert(cache_key, client.clone());
        Ok(client)
    }

    fn resolve_site_cookie(&self, site: &MediaSite, app: Option<&AppHandle>) -> (String, bool) {
        let mut cookie = site.cookie.trim().to_string();
        if let Some(handle) = app {
            if let Some(fresh) = harvest_cf_cookies(handle, site) {
                if fresh.contains("cf_clearance=") {
                    cookie = fresh;
                    let _ = self.store.update_cf_credentials(
                        &site.id,
                        Some(cookie.clone()),
                        Some(harvest_user_agent(site)),
                    );
                }
            }
        }
        let has_clearance = cookie.contains("cf_clearance=");
        // Danbooru 在没有 cf_clearance 时走公开 API 客户端模式，不携带残缺浏览器 Cookie 以免触发 CF 校验
        if site.kind == KIND_DANBOORU && !has_clearance {
            return (String::new(), false);
        }
        (cookie, has_clearance)
    }

    fn apply_site_headers(
        &self,
        req: reqwest::RequestBuilder,
        site: &MediaSite,
        cookie: &str,
    ) -> reqwest::RequestBuilder {
        let referer = format!("{}/", site.base_url.trim_end_matches('/'));
        let mut r = req
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
            .header("Referer", referer);
        if !cookie.is_empty() {
            r = r.header("Cookie", cookie);
        }
        r
    }

    pub fn list_sites(&self) -> Vec<Value> {
        self.store.list_public()
    }

    pub fn save_site(&self, id: &str, patch: &Value) -> Res<Value> {
        Ok(self.store.save(id, patch)?.public())
    }

    pub fn delete_site(&self, id: &str) -> Res<()> {
        self.store.delete(id)
    }

    pub fn reorder_sites(&self, ids: &[String]) -> Res<Vec<Value>> {
        let list = self.store.reorder(ids)?;
        Ok(list.iter().map(MediaSite::public).collect())
    }

    pub fn open_cf_verify(&self, app: &AppHandle, site_id: &str) -> Res<Value> {
        let site = self
            .store
            .get(site_id)
            .ok_or_else(|| DomainError::not_found("媒体站点不存在"))?;
        let net = self.net_config();
        self.log.warn(
            "cf.open_verify",
            json!({ "siteId": site.id, "baseUrl": site.base_url, "netMode": net.mode }),
        );
        let _ = open_cf_verify_window(app, &site, &net)?;
        Ok(json!({
            "opened": true,
            "siteId": site.id,
            "site": site.public(),
        }))
    }

    pub async fn check_cf_status(&self, app: &AppHandle, site_id: &str) -> Res<Value> {
        let site = self
            .store
            .get(site_id)
            .ok_or_else(|| DomainError::not_found("媒体站点不存在"))?;
        let status = probe_cf_ready(app, &site).await;
        let verified = status["verified"].as_bool().unwrap_or(false);
        self.log.info(
            "cf.check_status",
            json!({
                "siteId": site.id,
                "verified": verified,
                "windowOpen": status["windowOpen"],
                "hasClearance": status["hasClearance"],
                "title": status["title"],
                "url": status["url"],
            }),
        );
        let mut updated_site = site.clone();
        if verified {
            let cookie = status["cookie"]
                .as_str()
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty());
            let ua = status["userAgent"]
                .as_str()
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty());
            if let Ok(saved) = self.store.update_cf_credentials(&site.id, cookie, ua) {
                updated_site = saved;
            }
            hide_cf_verify_window(app, &site.id);
        }
        Ok(json!({
            "siteId": site.id,
            "verified": verified,
            "windowOpen": if verified { false } else { status["windowOpen"].as_bool().unwrap_or(false) },
            "hasClearance": updated_site.cookie.contains("cf_clearance="),
            "site": updated_site.public(),
        }))
    }

    pub async fn search_posts_with_app(
        &self,
        app: Option<&AppHandle>,
        site_id: &str,
        query: &str,
        prompt_query: &str,
        page: i64,
        limit: i64,
        sort: &str,
        rating: &str,
        ai_type_filter: &str,
        show_r18: bool,
    ) -> Res<Value> {
        let site = self
            .store
            .get(site_id)
            .ok_or_else(|| DomainError::not_found("媒体站点不存在"))?;

        match site.kind.as_str() {
            KIND_WEBPAGE => Err(DomainError::bad(
                "自定义网页卡片请直接在工作台内置网页标签页中打开",
            )),
            KIND_DANBOORU => {
                self.search_danbooru(
                    app,
                    &site,
                    query,
                    page.max(1),
                    limit.clamp(1, 100),
                    sort,
                    rating,
                )
                .await
            }
            KIND_AITAG => {
                self.search_aitag(
                    app,
                    &site,
                    query,
                    prompt_query,
                    page.max(1),
                    sort,
                    ai_type_filter,
                    show_r18,
                )
                .await
            }
            other => Err(DomainError::bad(format!("不支持的站点类型：{other}"))),
        }
    }

    pub async fn suggest_tags_with_app(
        &self,
        app: Option<&AppHandle>,
        site_id: &str,
        query: &str,
        category: &str,
    ) -> Res<Value> {
        let q = query.trim().replace(' ', "_");
        if q.is_empty() {
            return Ok(json!({ "suggestions": [] }));
        }
        let site = self
            .store
            .get(site_id)
            .unwrap_or_else(|| super::domain::builtin_sites()[0].clone());

        // 对 Danbooru（以及需要画师/标签补全的站点）调用 Danbooru autocomplete.json / tags.json
        let target_site = if site.kind == KIND_DANBOORU {
            site
        } else {
            self.store
                .get(super::domain::SITE_DANBOORU_ID)
                .unwrap_or_else(|| super::domain::builtin_sites()[0].clone())
        };

        let base = target_site.base_url.trim_end_matches('/');
        let enc_q = percent_encoding::utf8_percent_encode(&q, percent_encoding::NON_ALPHANUMERIC);
        let url = if category == "artist" {
            format!(
                "{base}/tags.json?search[name_matches]={enc_q}*&search[category]=1&search[order]=count&limit=12"
            )
        } else {
            format!(
                "{base}/autocomplete.json?search[query]={enc_q}&search[type]=tag_query&version=1&limit=14"
            )
        };

        let Ok(raw) = self.send_json_request(app, &target_site, &url).await else {
            return Ok(json!({ "suggestions": [] }));
        };
        let suggestions = parse_danbooru_suggestions(&raw);
        Ok(json!({ "suggestions": suggestions }))
    }

    /// Danbooru 独立画师页查询：对应 `/artists.json`，并通过 `/tags.json` 批量关联每位画师的作品数（post_count）。
    /// 当指定 `min_posts > 0` 时，自动向 Danbooru 连续扫描多页并按作品数门槛筛选出足够数量的有效画师。
    pub async fn search_artists_with_app(
        &self,
        app: Option<&AppHandle>,
        site_id: &str,
        name: &str,
        url_query: &str,
        order: &str,
        has_tag: &str,
        is_deleted: &str,
        min_posts: Option<i64>,
        page: i64,
        limit: i64,
    ) -> Res<Value> {
        let site = self
            .store
            .get(site_id)
            .filter(|s| s.kind == KIND_DANBOORU)
            .or_else(|| self.store.get(SITE_DANBOORU_ID))
            .unwrap_or_else(|| super::domain::builtin_sites()[0].clone());

        let base = site.base_url.trim_end_matches('/');
        let page = page.max(1);
        let limit = limit.clamp(1, 100);
        let min_posts_val = min_posts.unwrap_or(0).max(0);

        let order_param = match order {
            "updated_at" | "post_count" | "name" | "created_at" => order,
            _ => "created_at",
        };
        let mut base_params = format!("&search[order]={order_param}&only=id,name,other_names,group_name,is_deleted,updated_at,urls,tag[post_count]");

        let clean_name = name.trim().replace(' ', "_");
        if !clean_name.is_empty() {
            let enc = percent_encoding::utf8_percent_encode(
                &clean_name,
                percent_encoding::NON_ALPHANUMERIC,
            );
            base_params.push_str(&format!("&search[any_name_matches]=*{enc}*"));
        }

        let clean_url = url_query.trim();
        if !clean_url.is_empty() {
            let enc = percent_encoding::utf8_percent_encode(
                clean_url,
                percent_encoding::NON_ALPHANUMERIC,
            );
            base_params.push_str(&format!("&search[url_matches]=*{enc}*"));
        }

        // 设置了最小作品数门槛时直接使用 Danbooru 服务端关联条件 `search[tag][post_count]=>N`，
        // 单次请求直接命中符合门槛的画师，支持高速翻页且无需客户端多页穷举扫描
        if min_posts_val > 0 {
            base_params.push_str(&format!("&search[tag][post_count]=%3E{min_posts_val}"));
        } else if has_tag == "true" || has_tag == "yes" {
            base_params.push_str("&search[has_tag]=true");
        } else if has_tag == "false" || has_tag == "no" {
            base_params.push_str("&search[has_tag]=false");
        }

        match is_deleted {
            "true" | "yes" => base_params.push_str("&search[is_deleted]=true"),
            "false" | "no" => base_params.push_str("&search[is_deleted]=false"),
            _ => {}
        }

        let endpoint = format!("{base}/artists.json?page={page}&limit={limit}{base_params}");
        let raw = self.send_json_request(app, &site, &endpoint).await?;
        let arr = raw.as_array().cloned().unwrap_or_default();
        let mut artists: Vec<MediaArtist> =
            arr.iter().filter_map(parse_danbooru_artist).collect();
        self.backfill_artist_post_counts(app, &site, &mut artists)
            .await;
        if min_posts_val > 0 {
            artists.retain(|a| a.post_count > min_posts_val);
        }
        let has_more = arr.len() as i64 >= limit.min(20);
        Ok(json!({
            "site": site.public(),
            "page": page,
            "hasMore": has_more,
            "artists": artists,
        }))
    }

    async fn backfill_artist_post_counts(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
        artists: &mut [MediaArtist],
    ) {
        let base = site.base_url.trim_end_matches('/');
        let missing_names: Vec<String> = artists
            .iter()
            .filter(|a| a.post_count <= 0)
            .map(|a| a.name.clone())
            .collect();
        if missing_names.is_empty() {
            return;
        }
        for chunk in missing_names.chunks(50) {
            let names_csv = chunk.join(",");
            let enc_names = percent_encoding::utf8_percent_encode(
                &names_csv,
                percent_encoding::NON_ALPHANUMERIC,
            );
            let tags_url = format!(
                "{base}/tags.json?search[name_comma]={enc_names}&limit={}",
                chunk.len().max(20)
            );
            if let Ok(tags_raw) = self.send_json_request(app, site, &tags_url).await {
                if let Some(tags_arr) = tags_raw.as_array() {
                    let mut count_map: HashMap<String, i64> = HashMap::new();
                    for t in tags_arr {
                        if let Some(t_name) = t["name"].as_str() {
                            let c = t["post_count"].as_i64().unwrap_or(0);
                            count_map.insert(t_name.to_lowercase(), c);
                        }
                    }
                    for artist in artists.iter_mut() {
                        if artist.post_count <= 0 {
                            if let Some(c) = count_map.get(&artist.name.to_lowercase()) {
                                artist.post_count = *c;
                            }
                        }
                    }
                }
            }
        }
    }

    /// 获取某位 Danbooru 画师的 1 张代表作品图（同时若需要可回填 post_count）。
    pub async fn get_artist_preview_with_app(
        &self,
        app: Option<&AppHandle>,
        site_id: &str,
        artist_name: &str,
    ) -> Res<Value> {
        let site = self
            .store
            .get(site_id)
            .filter(|s| s.kind == KIND_DANBOORU)
            .or_else(|| self.store.get(SITE_DANBOORU_ID))
            .unwrap_or_else(|| super::domain::builtin_sites()[0].clone());

        let clean_tag = artist_name.trim().replace(' ', "_");
        if clean_tag.is_empty() {
            return Err(DomainError::bad("画师名称不能为空"));
        }

        let base = site.base_url.trim_end_matches('/');
        let enc_tag =
            percent_encoding::utf8_percent_encode(&clean_tag, percent_encoding::NON_ALPHANUMERIC);
        let posts_url = format!(
            "{base}/posts.json?tags={enc_tag}&limit=2&only=id,preview_file_url,large_file_url,file_url,image_width,image_height,rating,score,fav_count,created_at,tag_string_artist,tag_string_character,tag_string_copyright,tag_string_general,tag_string_meta"
        );

        let raw = self.send_json_request(app, &site, &posts_url).await?;
        let preview_post = raw
            .as_array()
            .and_then(|arr| arr.iter().find_map(|item| parse_danbooru_post(&site, item)));

        Ok(json!({
            "artistName": clean_tag,
            "post": preview_post,
        }))
    }

    pub async fn get_post_with_app(
        &self,
        app: Option<&AppHandle>,
        site_id: &str,
        post_id: &str,
    ) -> Res<Value> {
        let site = self
            .store
            .get(site_id)
            .ok_or_else(|| DomainError::not_found("媒体站点不存在"))?;

        match site.kind.as_str() {
            KIND_WEBPAGE => Err(DomainError::bad(
                "自定义网页卡片不支持单帖详情抓取，请在内置网页标签页浏览",
            )),
            KIND_DANBOORU => self.get_danbooru_post(app, &site, post_id).await,
            KIND_AITAG => self.get_aitag_post(app, &site, post_id).await,
            other => Err(DomainError::bad(format!("不支持的站点类型：{other}"))),
        }
    }

    fn resolve_site_for_url(&self, kind: &str, origin: &str, site_id_hint: Option<&str>) -> MediaSite {
        let fallback_id = if kind == KIND_DANBOORU {
            SITE_DANBOORU_ID
        } else {
            SITE_AITAG_ID
        };
        let mut site = site_id_hint
            .and_then(|id| self.store.get(id))
            .filter(|s| s.kind == kind)
            .or_else(|| self.store.get(fallback_id))
            .unwrap_or_else(|| {
                super::domain::builtin_sites()
                    .into_iter()
                    .find(|s| s.kind == kind)
                    .unwrap_or_else(|| super::domain::builtin_sites()[0].clone())
            });
        if !origin.is_empty() {
            site.base_url = origin.to_string();
        }
        site
    }

    /// 直接根据 AI TAG（或 Danbooru）URL 获取作品详情、列表数据或同源 API JSON。
    /// 支持示例：
    /// - `https://aitag.win/i/123456` / `https://aitag.win/work/123456` / `https://aitag.win/api/work/123456`
    /// - `https://aitag.win/?q=xxx&prompt=yyy&page=2&show_r18=1`
    /// - `https://aitag.win/rank/monthly?show_r18=1&page=1`
    /// - `https://danbooru.donmai.us/posts/123456`
    pub async fn fetch_by_url_with_app(
        &self,
        app: Option<&AppHandle>,
        url_raw: &str,
        site_id_hint: Option<&str>,
    ) -> Res<Value> {
        let trimmed = url_raw.trim();
        if trimmed.is_empty() {
            return Err(DomainError::bad("URL 地址不能为空"));
        }

        // 兼容直接传入纯作品 ID（如 "123456" 或 "#123456"）
        let bare_id = trimmed.trim_start_matches('#');
        if !bare_id.is_empty() && bare_id.chars().all(|c| c.is_ascii_digit()) {
            let sid = site_id_hint
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(SITE_AITAG_ID);
            let res = self.get_post_with_app(app, sid, bare_id).await?;
            let source_url = res["post"]["sourceUrl"]
                .as_str()
                .unwrap_or(trimmed)
                .to_string();
            return Ok(json!({
                "kind": "post",
                "siteId": sid,
                "url": source_url,
                "post": res["post"],
            }));
        }

        let normalized_url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else if trimmed.starts_with('/') {
            let sid = site_id_hint.unwrap_or(SITE_AITAG_ID);
            let base = self
                .store
                .get(sid)
                .map(|s| s.base_url)
                .unwrap_or_else(|| "https://aitag.win".to_string());
            format!("{}{}", base.trim_end_matches('/'), trimmed)
        } else {
            format!("https://{trimmed}")
        };

        let parsed = tauri::Url::parse(&normalized_url)
            .map_err(|e| DomainError::bad(format!("无法解析 URL 地址：{e}")))?;
        let host = parsed.host_str().unwrap_or("").to_lowercase();
        if host.is_empty() || !matches!(parsed.scheme(), "http" | "https") {
            return Err(DomainError::bad("请输入有效的 http/https URL 地址"));
        }
        let origin = match parsed.port() {
            Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
            None => format!("{}://{}", parsed.scheme(), host),
        };

        let segments: Vec<&str> = parsed
            .path_segments()
            .map(|it| it.filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        let query_map: HashMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        let is_danbooru_host = host.contains("danbooru")
            || host.contains("donmai.us")
            || (site_id_hint == Some(SITE_DANBOORU_ID)
                && matches!(segments.as_slice(), ["posts", ..]));

        // 1) Danbooru 单帖 URL：/posts/{id} 或 /posts/{id}.json
        if is_danbooru_host {
            if let Some(raw_id) = segments.get(1).filter(|_| segments.first() == Some(&"posts")) {
                let clean_id = raw_id.trim_end_matches(".json");
                if !clean_id.is_empty() && clean_id.chars().all(|c| c.is_ascii_digit()) {
                    let site = self.resolve_site_for_url(KIND_DANBOORU, &origin, site_id_hint);
                    let res = self.get_danbooru_post(app, &site, clean_id).await?;
                    return Ok(json!({
                        "kind": "post",
                        "siteId": site.id,
                        "url": parsed.as_str(),
                        "post": res["post"],
                    }));
                }
            }
            if segments.is_empty() || segments.first() == Some(&"posts") || segments.first() == Some(&"posts.json") {
                let site = self.resolve_site_for_url(KIND_DANBOORU, &origin, site_id_hint);
                let tags = query_map.get("tags").cloned().unwrap_or_default();
                let page = query_map
                    .get("page")
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(1)
                    .max(1);
                let limit = query_map
                    .get("limit")
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(40)
                    .clamp(1, 100);
                let res = self
                    .search_danbooru(app, &site, &tags, page, limit, "new", "all")
                    .await?;
                return Ok(json!({
                    "kind": "feed",
                    "siteId": site.id,
                    "url": parsed.as_str(),
                    "query": tags,
                    "promptQuery": "",
                    "page": page,
                    "sort": "new",
                    "showR18": false,
                    "site": res["site"],
                    "hasMore": res["hasMore"],
                    "total": res["total"],
                    "posts": res["posts"],
                }));
            }
        }

        // 2) AI TAG 单作品 URL：/i/{id}、/work/{id}、/works/{id}、/api/work/{id}
        let aitag_work_id = match segments.as_slice() {
            ["i", id] | ["work", id] | ["works", id] | ["api", "work", id] => {
                let clean = id
                    .trim_end_matches(".json")
                    .trim_end_matches(".html")
                    .trim();
                if !clean.is_empty() {
                    Some(clean.to_string())
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(work_id) = aitag_work_id {
            let site = self.resolve_site_for_url(KIND_AITAG, &origin, site_id_hint);
            let res = self.get_aitag_post(app, &site, &work_id).await?;
            return Ok(json!({
                "kind": "post",
                "siteId": site.id,
                "url": parsed.as_str(),
                "post": res["post"],
            }));
        }

        // 3) AI TAG 列表 / 搜索 / 排行榜 URL
        let site = self.resolve_site_for_url(KIND_AITAG, &origin, site_id_hint);
        let is_standard_aitag_feed = segments.is_empty()
            || matches!(
                segments.as_slice(),
                ["search"]
                    | ["works"]
                    | ["rank"]
                    | ["rank", "monthly"]
                    | ["api", "ai_works_search"]
                    | ["api", "rank", "monthly"]
            );

        if is_standard_aitag_feed {
            let q = query_map
                .get("q")
                .or_else(|| query_map.get("query"))
                .or_else(|| query_map.get("tag"))
                .or_else(|| query_map.get("tags"))
                .cloned()
                .unwrap_or_default();
            let prompt_q = query_map.get("prompt").cloned().unwrap_or_default();
            let page = query_map
                .get("page")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(1)
                .max(1);
            let show_r18 = query_map
                .get("show_r18")
                .or_else(|| query_map.get("r18"))
                .map(|v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(false);
            let ai_type = query_map
                .get("ai_type")
                .or_else(|| query_map.get("aiType"))
                .cloned()
                .unwrap_or_else(|| "all".to_string());
            let sort = if parsed.path().contains("rank")
                || parsed.path().contains("monthly")
                || query_map.get("sort").map(|s| s.as_str()) == Some("monthly")
            {
                "monthly"
            } else {
                "new"
            };

            let res = self
                .search_aitag(app, &site, &q, &prompt_q, page, sort, &ai_type, show_r18)
                .await?;
            return Ok(json!({
                "kind": "feed",
                "siteId": site.id,
                "url": parsed.as_str(),
                "query": q,
                "promptQuery": prompt_q,
                "page": page,
                "sort": sort,
                "aiTypeFilter": ai_type,
                "showR18": show_r18,
                "site": res["site"],
                "hasMore": res["hasMore"],
                "total": res["total"],
                "posts": res["posts"],
            }));
        }

        // 4) 其他 /api/... 同源 JSON 接口直接抓取原始 JSON
        if segments.first() == Some(&"api") {
            let raw = self.send_json_request(app, &site, parsed.as_str()).await?;
            return Ok(json!({
                "kind": "raw",
                "siteId": site.id,
                "url": parsed.as_str(),
                "data": raw,
            }));
        }

        Err(DomainError::bad(
            "暂不支持该 URL 格式；请输入 AI TAG 作品链接（如 https://aitag.win/i/123456）、搜索/排行榜链接或 API 地址",
        ))
    }

    /// 供后端协议层或导入功能直接拉取远程图片字节（自动携带站点 Referer、Cookie 与代理，并带轻量内存缓存）。
    pub async fn fetch_remote_bytes(
        &self,
        app: Option<&AppHandle>,
        site_id: &str,
        image_url: &str,
    ) -> Res<(Vec<u8>, String)> {
        let cache_key = format!("{site_id}|{image_url}");
        if let Some(hit) = self
            .proxy_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
        {
            return Ok(hit);
        }

        let site = self
            .store
            .get(site_id)
            .unwrap_or_else(|| super::domain::builtin_sites()[0].clone());
        let (cookie, has_clearance) = self.resolve_site_cookie(&site, app);
        let client = self.build_client(&site, 45, has_clearance)?;
        let req = self.apply_site_headers(client.get(image_url), &site, &cookie);
        let resp = req.send().await.map_err(|e| {
            DomainError::bad(format!("下载远程图片失败：{}", describe_err(&e)))
        })?;
        let status = resp.status().as_u16();
        if status == 403 || status == 503 {
            return Err(DomainError::new(
                format!("{CF_CHALLENGE_PREFIX}站点 {} 需要完成安全验证", site.name),
                403,
            ));
        }
        if !resp.status().is_success() {
            return Err(DomainError::bad(format!(
                "远程图片返回 HTTP {status}"
            )));
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("image/webp")
            .to_string();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| DomainError::bad(format!("读取远程图片内容失败：{e}")))?;
        let vec = bytes.to_vec();
        self.proxy_cache
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cache_key, vec.clone(), content_type.clone());
        Ok((vec, content_type))
    }

    fn prefer_cf_bridge(&self, site_id: &str) -> bool {
        self.cf_bridge_preferred
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(site_id)
    }

    fn mark_cf_bridge_preferred(&self, site_id: &str) {
        self.cf_bridge_preferred
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(site_id.to_string());
    }

    async fn send_json_request(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
        url: &str,
    ) -> Res<Value> {
        // 1) 仅对已确认被 Cloudflare 拦截过（需要 WebView2 真实 TLS 会话）的站点优先走同源桥接；
        //    其余情况优先使用高并发、复用连接池的 reqwest 直连，避免不必要的 WebView2 冷启动与桥接开销。
        if let Some(handle) = app {
            if self.prefer_cf_bridge(&site.id) {
                let net = self.net_config();
                if let Some(bridge_res) =
                    webview_fetch_json(handle, site, &net, url, Some(&self.log)).await
                {
                    match &bridge_res {
                        Ok(_) => {
                            self.log.info("http.bridge_ok", json!({ "siteId": site.id, "url": url }));
                            return bridge_res;
                        }
                        Err(e) => {
                            self.log.warn(
                                "http.bridge_err",
                                json!({ "siteId": site.id, "url": url, "status": e.status, "msg": e.message }),
                            );
                        }
                    }
                }
            }
        }

        let (mut cookie, mut has_clearance) = self.resolve_site_cookie(site, app);
        let client = self.build_client(site, 25, has_clearance)?;
        let req = self.apply_site_headers(client.get(url), site, &cookie);
        let resp = req.send().await.map_err(|e| {
            self.log.error(
                "http.reqwest_err",
                json!({ "siteId": site.id, "url": url, "err": describe_err(&e) }),
            );
            DomainError::new(
                format!("无法连接 {}：{}", site.name, describe_err(&e)),
                502,
            )
        })?;
        let mut status = resp.status().as_u16();
        let mut content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        let mut body = resp
            .text()
            .await
            .map_err(|e| DomainError::bad(format!("读取 {} 响应失败：{e}", site.name)))?;

        // 如果 Danbooru 曾保存过过期/不匹配的 cf_clearance Cookie 导致 reqwest 被 403，
        // 自动清空过期 Cookie 并退回免盾 REST API 模式重试一次。
        if site.kind == KIND_DANBOORU
            && has_clearance
            && is_cf_challenge_response(status, &content_type, &body)
        {
            let _ = self.store.clear_cf_credentials(&site.id);
            cookie.clear();
            has_clearance = false;
            if let Ok(fallback_client) = self.build_client(site, 25, false) {
                let retry_req = self.apply_site_headers(fallback_client.get(url), site, "");
                if let Ok(retry_resp) = retry_req.send().await {
                    status = retry_resp.status().as_u16();
                    content_type = retry_resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_lowercase();
                    if let Ok(retry_body) = retry_resp.text().await {
                        body = retry_body;
                    }
                }
            }
        }

        if is_cf_challenge_response(status, &content_type, &body) {
            self.log.warn(
                "http.cf_challenge",
                json!({
                    "siteId": site.id,
                    "url": url,
                    "status": status,
                    "ct": content_type,
                    "hasCookie": !cookie.trim().is_empty(),
                    "hasClearance": has_clearance,
                }),
            );
            // 若存在已通过验证的同源 WebView2 窗口，直接在其内部发起同源 fetch 以绕过 reqwest TLS 指纹拦截
            if let Some(handle) = app {
                let net = self.net_config();
                if let Some(bridge_res) =
                    webview_fetch_json(handle, site, &net, url, Some(&self.log)).await
                {
                    if bridge_res.is_ok() {
                        self.mark_cf_bridge_preferred(&site.id);
                    }
                    return bridge_res;
                }
            }
            return Err(DomainError::new(
                format!(
                    "{CF_CHALLENGE_PREFIX}{} 触发了 Cloudflare 安全验证，请在验证窗口完成验证后自动继续",
                    site.name
                ),
                403,
            ));
        }

        if status >= 400 {
            self.log.warn(
                "http.status_err",
                json!({ "siteId": site.id, "url": url, "status": status }),
            );
            return Err(DomainError::new(
                format!("{} 请求失败 (HTTP {status})", site.name),
                status,
            ));
        }

        match serde_json::from_str::<Value>(&body) {
            Ok(v) => Ok(v),
            Err(_) => {
                if is_cf_challenge_response(200, &content_type, &body) {
                    if let Some(handle) = app {
                        let net = self.net_config();
                        if let Some(bridge_res) =
                            webview_fetch_json(handle, site, &net, url, Some(&self.log)).await
                        {
                            if bridge_res.is_ok() {
                                self.mark_cf_bridge_preferred(&site.id);
                            }
                            return bridge_res;
                        }
                    }
                    Err(DomainError::new(
                        format!(
                            "{CF_CHALLENGE_PREFIX}{} 返回了安全验证页面，请完成验证后自动继续",
                            site.name
                        ),
                        403,
                    ))
                } else {
                    Err(DomainError::bad(format!(
                        "{} 返回的数据不是有效的 JSON",
                        site.name
                    )))
                }
            }
        }
    }

    async fn search_danbooru(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
        query: &str,
        page: i64,
        limit: i64,
        sort: &str,
        rating: &str,
    ) -> Res<Value> {
        let base = site.base_url.trim_end_matches('/');
        let base_tags = if !query.trim().is_empty() {
            query.trim()
        } else {
            site.default_query.trim()
        };

        let mut tag_tokens: Vec<String> = base_tags
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();

        // Danbooru 免费匿名查询最多允许 2 个 tag token；仅在词数充裕时自动追加 rating / order 元标签
        if !rating.is_empty() && rating != "all" && tag_tokens.len() < 2 {
            let r_tag = match rating {
                "g" | "s" | "q" | "e" => Some(format!("rating:{rating}")),
                "safe" => Some("rating:g".to_string()),
                _ => None,
            };
            if let Some(rt) = r_tag {
                if !tag_tokens.iter().any(|t| t.starts_with("rating:")) {
                    tag_tokens.push(rt);
                }
            }
        }

        if !sort.is_empty() && sort != "new" && tag_tokens.len() < 2 {
            let order_tag = match sort {
                "score" => Some("order:score".to_string()),
                "favcount" | "rank" | "monthly" => Some("order:favcount".to_string()),
                _ => None,
            };
            if let Some(ot) = order_tag {
                if !tag_tokens.iter().any(|t| t.starts_with("order:")) {
                    tag_tokens.push(ot);
                }
            }
        }

        let tags = tag_tokens.join(" ");
        let encoded_tags: String =
            percent_encoding::utf8_percent_encode(&tags, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let url = if tags.is_empty() {
            format!("{base}/posts.json?page={page}&limit={limit}")
        } else {
            format!("{base}/posts.json?page={page}&limit={limit}&tags={encoded_tags}")
        };

        let raw = self.send_json_request(app, site, &url).await?;
        let arr = raw.as_array().cloned().unwrap_or_default();
        let posts: Vec<MediaPost> = arr
            .iter()
            .filter_map(|item| parse_danbooru_post(site, item))
            .collect();
        let has_more = arr.len() as i64 >= limit.min(20);

        Ok(json!({
            "site": site.public(),
            "page": page,
            "hasMore": has_more,
            "total": Value::Null,
            "posts": posts,
        }))
    }

    async fn get_danbooru_post(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
        post_id: &str,
    ) -> Res<Value> {
        let base = site.base_url.trim_end_matches('/');
        let clean_id = post_id.trim();
        let url = format!("{base}/posts/{clean_id}.json");
        let raw = self.send_json_request(app, site, &url).await?;
        let post = parse_danbooru_post(site, &raw)
            .ok_or_else(|| DomainError::not_found("未找到该 Danbooru 作品或无可用图片"))?;
        Ok(json!({
            "post": post,
        }))
    }

    async fn ensure_aitag_asset_base(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
    ) -> String {
        if self.aitag_config_loaded.load(Ordering::Relaxed) {
            return self
                .aitag_asset_base
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
        }
        let base = site.base_url.trim_end_matches('/');
        let cfg_url = format!("{base}/api/config");
        if let Ok(cfg) = self.send_json_request(app, site, &cfg_url).await {
            self.aitag_config_loaded.store(true, Ordering::Relaxed);
            if let Some(asset_url) = cfg["asset_base_url"].as_str().filter(|s| !s.trim().is_empty())
            {
                let normalized = if asset_url.ends_with('/') {
                    asset_url.to_string()
                } else {
                    format!("{asset_url}/")
                };
                *self
                    .aitag_asset_base
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = normalized.clone();
                return normalized;
            }
        }
        self.aitag_asset_base
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    async fn search_aitag(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
        query: &str,
        prompt_query: &str,
        page: i64,
        sort: &str,
        ai_type_filter: &str,
        show_r18: bool,
    ) -> Res<Value> {
        let base = site.base_url.trim_end_matches('/');
        let asset_base = self.ensure_aitag_asset_base(app, site).await;
        let base_q = if !query.trim().is_empty() {
            query.trim().to_string()
        } else {
            site.default_query.trim().to_string()
        };
        let q = if !ai_type_filter.trim().is_empty() && ai_type_filter != "all" {
            if base_q.is_empty() {
                ai_type_filter.trim().to_string()
            } else if !base_q.to_lowercase().contains(&ai_type_filter.to_lowercase()) {
                format!("{} {}", ai_type_filter.trim(), base_q)
            } else {
                base_q
            }
        } else {
            base_q
        };
        let prompt = prompt_query.trim();
        let r18_flag = if show_r18 { "1" } else { "0" };

        let endpoint = if sort == "monthly" && q.is_empty() && prompt.is_empty() {
            format!(
                "{base}/api/rank/monthly?sensitive_policy={AITAG_SENSITIVE_POLICY}&show_r18={r18_flag}&page={page}&page_size=60&period=current"
            )
        } else {
            let mut u = format!(
                "{base}/api/ai_works_search?sensitive_policy={AITAG_SENSITIVE_POLICY}&show_r18={r18_flag}&page={page}&page_size=60"
            );
            if !q.is_empty() {
                let enc_q = percent_encoding::utf8_percent_encode(
                    &q,
                    percent_encoding::NON_ALPHANUMERIC,
                );
                u.push_str(&format!("&q={enc_q}"));
            }
            if !prompt.is_empty() {
                let enc_p = percent_encoding::utf8_percent_encode(
                    prompt,
                    percent_encoding::NON_ALPHANUMERIC,
                );
                u.push_str(&format!("&prompt={enc_p}"));
            }
            u
        };

        let raw = self.send_json_request(app, site, &endpoint).await?;
        let total = raw["total"].as_i64().unwrap_or(0);
        let items = raw["items"].as_array().cloned().unwrap_or_default();
        let posts: Vec<MediaPost> = items
            .iter()
            .filter_map(|item| parse_aitag_list_item(site, &asset_base, item))
            .collect();
        let has_more = (page * 60) < total || items.len() >= 60;

        Ok(json!({
            "site": site.public(),
            "page": page,
            "hasMore": has_more,
            "total": total,
            "posts": posts,
        }))
    }

    async fn get_aitag_post(
        &self,
        app: Option<&AppHandle>,
        site: &MediaSite,
        post_id: &str,
    ) -> Res<Value> {
        let clean_id = post_id.trim();
        let asset_base = self.ensure_aitag_asset_base(app, site).await;

        let cached = self
            .aitag_work_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(clean_id)
            .cloned();

        let raw = if let Some(hit) = cached {
            hit
        } else {
            let base = site.base_url.trim_end_matches('/');
            let url = format!("{base}/api/work/{clean_id}");
            let data = self.send_json_request(app, site, &url).await?;
            let mut guard = self
                .aitag_work_cache
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if guard.len() > 400 {
                guard.clear();
            }
            guard.insert(clean_id.to_string(), data.clone());
            data
        };

        let post = parse_aitag_detail(site, &asset_base, &raw)
            .ok_or_else(|| DomainError::not_found("未找到该 AI TAG 作品详情"))?;
        Ok(json!({
            "post": post,
        }))
    }
}

pub fn is_cf_challenge_response(status: u16, content_type: &str, body: &str) -> bool {
    let lower = body.to_lowercase();
    if (status == 403 || status == 503)
        && (lower.contains("just a moment")
            || lower.contains("cf_chl_opt")
            || lower.contains("challenges.cloudflare.com")
            || lower.contains("cloudflare")
            || lower.contains("请稍候")
            || lower.contains("attention required"))
    {
        return true;
    }
    if content_type.contains("text/html")
        && (lower.contains("<title>just a moment...</title>")
            || lower.contains("window._cf_chl_opt")
            || lower.contains("/cdn-cgi/challenge-platform/"))
    {
        return true;
    }
    false
}

fn split_space_tags(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|s| s.trim().replace('_', " "))
        .filter(|s| !s.is_empty())
        .collect()
}

fn danbooru_category_name(cat: i64) -> &'static str {
    match cat {
        1 => "artist",
        3 => "copyright",
        4 => "character",
        5 => "meta",
        _ => "general",
    }
}

pub fn parse_danbooru_suggestions(raw: &Value) -> Vec<MediaTagSuggestion> {
    let Some(arr) = raw.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let name = item["value"]
            .as_str()
            .or_else(|| item["name"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let label = item["label"]
            .as_str()
            .unwrap_or(&name)
            .trim()
            .replace('_', " ");
        let cat_id = item["category"].as_i64().unwrap_or(0);
        let post_count = item["post_count"].as_i64().unwrap_or(0);
        out.push(MediaTagSuggestion {
            name,
            label,
            category: danbooru_category_name(cat_id).to_string(),
            post_count,
        });
    }
    out
}

pub fn parse_danbooru_post(site: &MediaSite, item: &Value) -> Option<MediaPost> {
    let id_num = item["id"].as_i64().or_else(|| item["id"].as_str()?.parse().ok())?;
    let id = id_num.to_string();

    let file_url = item["file_url"]
        .as_str()
        .or_else(|| item["large_file_url"].as_str())
        .or_else(|| item["preview_file_url"].as_str())
        .unwrap_or("")
        .to_string();
    let sample_url = item["large_file_url"]
        .as_str()
        .or_else(|| item["file_url"].as_str())
        .or_else(|| item["preview_file_url"].as_str())
        .unwrap_or("")
        .to_string();
    let preview_url = item["preview_file_url"]
        .as_str()
        .or_else(|| item["large_file_url"].as_str())
        .or_else(|| item["file_url"].as_str())
        .unwrap_or("")
        .to_string();

    if preview_url.is_empty() && sample_url.is_empty() && file_url.is_empty() {
        return None;
    }

    let artists = split_space_tags(item["tag_string_artist"].as_str().unwrap_or(""));
    let tags_character = split_space_tags(item["tag_string_character"].as_str().unwrap_or(""));
    let tags_copyright = split_space_tags(item["tag_string_copyright"].as_str().unwrap_or(""));
    let tags_general = split_space_tags(item["tag_string_general"].as_str().unwrap_or(""));
    let tags_meta = split_space_tags(item["tag_string_meta"].as_str().unwrap_or(""));

    let mut prompt_parts: Vec<String> = Vec::new();
    prompt_parts.extend(artists.iter().cloned());
    prompt_parts.extend(tags_character.iter().cloned());
    prompt_parts.extend(tags_copyright.iter().cloned());
    prompt_parts.extend(tags_general.iter().cloned());
    let prompt = prompt_parts.join(", ");

    let title = if !tags_character.is_empty() {
        tags_character.join(" / ")
    } else if !artists.is_empty() {
        format!("by {}", artists.join(", "))
    } else {
        format!("Post #{id}")
    };

    let width = item["image_width"].as_i64().unwrap_or(1000).max(1);
    let height = item["image_height"].as_i64().unwrap_or(1000).max(1);
    let base = site.base_url.trim_end_matches('/');
    let source_url = format!("{base}/posts/{id}");

    Some(MediaPost {
        id,
        site_id: site.id.clone(),
        site_kind: KIND_DANBOORU.into(),
        title,
        caption: String::new(),
        preview_url: if preview_url.is_empty() {
            sample_url.clone()
        } else {
            preview_url.clone()
        },
        sample_url: if sample_url.is_empty() {
            file_url.clone()
        } else {
            sample_url.clone()
        },
        file_url: if file_url.is_empty() {
            sample_url.clone()
        } else {
            file_url.clone()
        },
        source_url,
        width,
        height,
        artists: artists.clone(),
        tags_general,
        tags_character,
        tags_copyright,
        tags_meta,
        tag_translations: Vec::new(),
        prompt: prompt.clone(),
        negative_prompt: String::new(),
        ai_type: "Danbooru".into(),
        model: String::new(),
        author_name: artists.first().cloned().unwrap_or_default(),
        author_id: String::new(),
        created_at: item["created_at"].as_str().unwrap_or("").to_string(),
        score: item["score"].as_i64().unwrap_or(0),
        fav_count: item["fav_count"].as_i64().unwrap_or(0),
        rating: item["rating"].as_str().unwrap_or("g").to_string(),
        image_count: 1,
        pages: vec![MediaPostPage {
            index: 0,
            preview_url,
            file_url,
            model: String::new(),
            prompt,
            negative_prompt: String::new(),
            raw_json: String::new(),
            params: json!({}),
        }],
        raw_params: json!({}),
    })
}

pub fn parse_danbooru_artist(item: &Value) -> Option<MediaArtist> {
    let id = match &item["id"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => return None,
    };
    let name = item["name"].as_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let other_names = item["other_names"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let group_name = item["group_name"].as_str().unwrap_or("").trim().to_string();
    let is_deleted = item["is_deleted"].as_bool().unwrap_or(false);
    let updated_at = item["updated_at"].as_str().unwrap_or("").to_string();
    let post_count = item["tag"]["post_count"]
        .as_i64()
        .or_else(|| item["post_count"].as_i64())
        .unwrap_or(0);

    let mut urls: Vec<String> = Vec::new();
    if let Some(u_arr) = item["urls"].as_array() {
        for u in u_arr {
            if let Some(s) = u.as_str() {
                if !s.trim().is_empty() {
                    urls.push(s.trim().to_string());
                }
            } else if let Some(s) = u["url"].as_str() {
                let is_active = u["is_active"].as_bool().unwrap_or(true);
                if is_active && !s.trim().is_empty() {
                    urls.push(s.trim().to_string());
                }
            }
        }
    }

    Some(MediaArtist {
        id,
        name,
        other_names,
        group_name,
        post_count,
        is_deleted,
        updated_at,
        urls,
        preview_post: None,
    })
}

fn parse_json_str_array(v: &Value) -> Vec<String> {
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(s) = v.as_str() {
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(s) {
            return arr
                .into_iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
        }
    }
    Vec::new()
}

fn aitag_file_stem_from_original_url(url: &str, work_id: &str) -> String {
    if let Some(last) = url.rsplit('/').next() {
        let no_query = last.split('?').next().unwrap_or(last);
        if let Some((stem, _ext)) = no_query.rsplit_once('.') {
            if !stem.is_empty() {
                return stem.to_string();
            }
        }
    }
    format!("{work_id}_p0")
}

fn build_aitag_cdn_url(asset_base: &str, ai_type: &str, author_id: &str, file_stem: &str) -> String {
    let base = if asset_base.trim().is_empty() {
        DEFAULT_AITAG_ASSET_BASE.to_string()
    } else if asset_base.ends_with('/') {
        asset_base.to_string()
    } else {
        format!("{asset_base}/")
    };
    let folder = if ai_type.trim().is_empty() {
        "NAI"
    } else {
        ai_type.trim()
    };
    let clean_stem = file_stem
        .trim_end_matches(".webp")
        .trim_end_matches(".png")
        .trim_end_matches(".jpg");
    format!("{base}{folder}/{author_id}/{clean_stem}.webp")
}

pub fn parse_aitag_list_item(
    site: &MediaSite,
    asset_base: &str,
    item: &Value,
) -> Option<MediaPost> {
    let id = match &item["id"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => return None,
    };
    let author_id = match &item["userId"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_string(),
        _ => match &item["userid"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().to_string(),
            _ => String::new(),
        },
    };
    let author_name = item["userName"]
        .as_str()
        .or_else(|| item["author_name"].as_str())
        .unwrap_or("")
        .to_string();
    let ai_type = item["AI_type"]
        .as_str()
        .or_else(|| item["ai_type"].as_str())
        .unwrap_or("NAI")
        .to_string();
    let title = item["title"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("作品 #{id}"));
    let tags = parse_json_str_array(&item["tags"]);
    let orig_urls = parse_json_str_array(&item["original_urls"]);
    let first_stem = orig_urls
        .first()
        .map(|u| aitag_file_stem_from_original_url(u, &id))
        .unwrap_or_else(|| format!("{id}_p0"));
    let first_url = build_aitag_cdn_url(asset_base, &ai_type, &author_id, &first_stem);
    let image_count = item["image_count"]
        .as_i64()
        .unwrap_or_else(|| orig_urls.len().max(1) as i64);

    let base = site.base_url.trim_end_matches('/');
    let source_url = format!("{base}/i/{id}");

    let mut list_artists: Vec<String> = Vec::new();
    for t in &tags {
        let lower = t.to_lowercase();
        if lower.starts_with("artist:") {
            let clean = t["artist:".len()..].trim().replace('_', " ");
            if !clean.is_empty() && !list_artists.iter().any(|a| a.eq_ignore_ascii_case(&clean)) {
                list_artists.push(clean);
            }
        }
    }

    let caption = item["caption"].as_str().unwrap_or("").trim().to_string();

    Some(MediaPost {
        id,
        site_id: site.id.clone(),
        site_kind: KIND_AITAG.into(),
        title,
        caption,
        preview_url: first_url.clone(),
        sample_url: first_url.clone(),
        file_url: first_url,
        source_url,
        width: 1000,
        height: 1200,
        artists: list_artists,
        tags_general: tags,
        tags_character: Vec::new(),
        tags_copyright: Vec::new(),
        tags_meta: vec![ai_type.clone()],
        tag_translations: Vec::new(),
        prompt: String::new(),
        negative_prompt: String::new(),
        ai_type,
        model: String::new(),
        author_name,
        author_id,
        created_at: item["create_date"].as_str().unwrap_or("").to_string(),
        score: item["total_view"].as_i64().unwrap_or(0),
        fav_count: item["total_bookmarks"].as_i64().unwrap_or(0),
        rating: "g".into(),
        image_count,
        pages: Vec::new(),
        raw_params: json!({}),
    })
}

fn extract_prompt_and_uc_from_ai_json(ai_json_raw: &Value, fallback_prompt: &str) -> (String, String, Value, i64, i64) {
    let parsed: Value = match ai_json_raw {
        Value::Object(_) => ai_json_raw.clone(),
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
        _ => json!({}),
    };

    let comment: Value = match &parsed["Comment"] {
        Value::Object(_) => parsed["Comment"].clone(),
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
        _ => json!({}),
    };

    let prompt = comment["prompt"]
        .as_str()
        .or_else(|| comment["v4_prompt"]["caption"]["base_caption"].as_str())
        .or_else(|| parsed["Description"].as_str())
        .or_else(|| parsed["prompt"].as_str())
        .unwrap_or(fallback_prompt)
        .trim()
        .to_string();

    let uc = comment["uc"]
        .as_str()
        .or_else(|| comment["v4_negative_prompt"]["caption"]["base_caption"].as_str())
        .or_else(|| parsed["uc"].as_str())
        .or_else(|| parsed["negative_prompt"].as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    let width = comment["width"]
        .as_i64()
        .or_else(|| parsed["width"].as_i64())
        .unwrap_or(1000)
        .max(1);
    let height = comment["height"]
        .as_i64()
        .or_else(|| parsed["height"].as_i64())
        .unwrap_or(1200)
        .max(1);

    let params = if comment.is_object() && !comment.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        comment
    } else {
        parsed
    };

    (prompt, uc, params, width, height)
}

fn aitag_page_index(file_name: &str) -> usize {
    if let Some((_, suffix)) = file_name.rsplit_once("_p") {
        let digits: String = suffix.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<usize>() {
            return n;
        }
    }
    0
}

fn parse_aitag_tag_translations(tags: &[String], raw_trans: &Value) -> Vec<MediaTagItem> {
    let mut map: HashMap<String, String> = HashMap::new();
    if let Some(arr) = raw_trans.as_array() {
        for entry in arr {
            let tag = entry["tag"].as_str().unwrap_or("").trim();
            if tag.is_empty() {
                continue;
            }
            let zh = entry["translations"]["zh-CN"]
                .as_str()
                .or_else(|| entry["translations"]["zh"].as_str())
                .or_else(|| entry["translation_versions"]["zh-CN"]["crowdin"].as_str())
                .or_else(|| entry["translation_versions"]["zh-CN"]["ai"]["tag"].as_str())
                .or_else(|| entry["translations"]["en"].as_str())
                .unwrap_or("")
                .trim();
            if !zh.is_empty() && zh != tag {
                map.insert(tag.to_string(), zh.to_string());
            }
        }
    }
    tags.iter()
        .map(|t| MediaTagItem {
            name: t.clone(),
            translated: map.get(t).cloned().unwrap_or_default(),
        })
        .collect()
}

pub fn parse_aitag_detail(
    site: &MediaSite,
    asset_base: &str,
    data: &Value,
) -> Option<MediaPost> {
    let work = data.get("work").unwrap_or(data);
    let id = match &work["id"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => return None,
    };
    let author_id = match &work["userid"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_string(),
        _ => match &work["userId"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().to_string(),
            _ => String::new(),
        },
    };
    let author_name = work["userName"]
        .as_str()
        .or_else(|| work["author_name"].as_str())
        .unwrap_or("")
        .to_string();
    let ai_type = work["ai_type"]
        .as_str()
        .or_else(|| work["AI_type"].as_str())
        .unwrap_or("NAI")
        .to_string();
    let title = work["title"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("作品 #{id}"));
    let caption = work["caption"].as_str().unwrap_or("").trim().to_string();
    let tags = parse_json_str_array(&work["tags"]);
    let tag_translations = parse_aitag_tag_translations(&tags, &work["tag_translations"]);

    let mut images_arr = data["images"].as_array().cloned().unwrap_or_default();
    images_arr.sort_by_key(|img| {
        aitag_page_index(img["file_name"].as_str().unwrap_or(""))
    });

    let mut pages: Vec<MediaPostPage> = Vec::new();
    let mut first_prompt = String::new();
    let mut first_uc = String::new();
    let mut first_model = String::new();
    let mut first_params = json!({});
    let mut first_w = 1000;
    let mut first_h = 1200;

    for (idx, img) in images_arr.iter().enumerate() {
        let img_type = img["image_type"].as_str().unwrap_or(&ai_type);
        let img_author = match &img["author_id"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
            _ => author_id.clone(),
        };
        let file_name = img["file_name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("{id}_p{idx}"));
        let url = build_aitag_cdn_url(asset_base, img_type, &img_author, &file_name);
        let fallback_prompt = img["prompt_text"].as_str().unwrap_or("");
        let (prompt, uc, params, w, h) =
            extract_prompt_and_uc_from_ai_json(&img["ai_json"], fallback_prompt);
        let model = img["model"].as_str().unwrap_or("").to_string();
        let raw_json = match &img["ai_json"] {
            Value::String(s) => {
                if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                    serde_json::to_string_pretty(&parsed).unwrap_or_else(|_| s.clone())
                } else {
                    s.clone()
                }
            }
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        };

        if idx == 0 {
            first_prompt = prompt.clone();
            first_uc = uc.clone();
            first_model = model.clone();
            first_params = params.clone();
            first_w = w;
            first_h = h;
        }

        pages.push(MediaPostPage {
            index: idx,
            preview_url: url.clone(),
            file_url: url,
            model,
            prompt,
            negative_prompt: uc,
            raw_json,
            params,
        });
    }

    let first_url = pages
        .first()
        .map(|p| p.file_url.clone())
        .unwrap_or_else(|| build_aitag_cdn_url(asset_base, &ai_type, &author_id, &format!("{id}_p0")));

    let mut artists = extract_artists(&first_prompt).0;
    for t in &tags {
        let lower = t.to_lowercase();
        if lower.starts_with("artist:") {
            let clean = t["artist:".len()..].trim().replace('_', " ");
            if !clean.is_empty() && !artists.iter().any(|a| a.eq_ignore_ascii_case(&clean)) {
                artists.push(clean);
            }
        }
    }
    let base = site.base_url.trim_end_matches('/');

    Some(MediaPost {
        id: id.clone(),
        site_id: site.id.clone(),
        site_kind: KIND_AITAG.into(),
        title,
        caption,
        preview_url: first_url.clone(),
        sample_url: first_url.clone(),
        file_url: first_url,
        source_url: format!("{base}/i/{id}"),
        width: first_w,
        height: first_h,
        artists,
        tags_general: tags,
        tags_character: Vec::new(),
        tags_copyright: Vec::new(),
        tags_meta: if first_model.is_empty() {
            vec![ai_type.clone()]
        } else {
            vec![ai_type.clone(), first_model.clone()]
        },
        tag_translations,
        prompt: first_prompt,
        negative_prompt: first_uc,
        ai_type,
        model: first_model,
        author_name,
        author_id,
        created_at: work["create_date"].as_str().unwrap_or("").to_string(),
        score: work["total_view"].as_i64().unwrap_or(0),
        fav_count: work["total_bookmarks"].as_i64().unwrap_or(0),
        rating: "g".into(),
        image_count: pages.len().max(1) as i64,
        pages,
        raw_params: first_params,
    })
}
