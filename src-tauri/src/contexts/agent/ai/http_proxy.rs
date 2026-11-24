//! HTTP 代理适配层：统一复用工作台 `settings.network` 的代理配置（system / custom / none）。

use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::generation::nai_client::NetConfig;

static NET_CONFIG: OnceLock<RwLock<NetConfig>> = OnceLock::new();

fn store() -> &'static RwLock<NetConfig> {
    NET_CONFIG.get_or_init(|| {
        RwLock::new(NetConfig {
            mode: "system".into(),
            proxy_url: String::new(),
            connect_timeout: 15.0,
        })
    })
}

pub fn set_net_config(cfg: NetConfig) {
    if let Ok(mut g) = store().write() {
        *g = cfg;
    }
}

pub fn current_net_config() -> NetConfig {
    store()
        .read()
        .map(|g| g.clone())
        .unwrap_or(NetConfig {
            mode: "system".into(),
            proxy_url: String::new(),
            connect_timeout: 15.0,
        })
}

pub fn build_client(mut builder: reqwest::ClientBuilder) -> AppResult<reqwest::Client> {
    let cfg = current_net_config();
    match cfg.mode.trim() {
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
                let proxy = reqwest::Proxy::all(&url)
                    .map_err(|e| AppError::Config(format!("无效代理地址 `{url}`: {e}")))?;
                builder = builder.proxy(proxy);
            }
        }
        _ => {}
    }
    let _ = Duration::from_secs_f64(cfg.connect_timeout.clamp(3.0, 60.0));
    builder.build().map_err(AppError::from)
}
