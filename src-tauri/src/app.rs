//! 装配：把事件库、投影器和各个上下文的服务拼起来（对应 Python 的 `create_app`）。

use crate::contexts::agent::service::AgentService;
use crate::contexts::gallery::application::{
    ensure_default_album, ensure_single_artist_album, GalleryService,
};
use crate::contexts::gallery::migrate::migrate_legacy;
use crate::contexts::gallery::projectors::GalleryProjector;
use crate::contexts::generation::application::GenerationService;
use crate::contexts::generation::accounts::AccountStore;
use crate::contexts::generation::nai_client::{NaiGateway, NetConfig, TokenVault};
use crate::contexts::generation::projectors::GenerationProjector;
use crate::contexts::identity::IdentityProjector;
use crate::contexts::lottery::application::LotteryService;
use crate::contexts::lottery::projectors::LotteryProjector;
use crate::contexts::media::service::MediaService;
use crate::contexts::settings::application::SettingsService;
use crate::contexts::settings::projectors::SettingsProjector;
use crate::contexts::storage;
use crate::kernel::blobs::BlobStore;
use crate::kernel::bus::{Kernel, Projector};
use crate::kernel::logger::AppLogger;
use crate::kernel::refs::RefsProjector;
use crate::kernel::store::EventStore;
use crate::kernel::Res;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 投影器的顺序要和 Python 版一致（同一事件里先后写入互相有依赖）。
pub fn projectors() -> Vec<Box<dyn Projector>> {
    vec![
        Box::new(GalleryProjector),
        Box::new(LotteryProjector),
        Box::new(GenerationProjector),
        Box::new(IdentityProjector),
        Box::new(SettingsProjector),
        Box::new(RefsProjector),
    ]
}

pub struct Services {
    pub data_dir: PathBuf,
    pub kernel: Arc<Kernel>,
    pub logger: Arc<AppLogger>,
    pub gallery: Arc<GalleryService>,
    pub lottery: Arc<LotteryService>,
    pub settings: Arc<SettingsService>,
    pub generation: Arc<GenerationService>,
    pub media: Arc<MediaService>,
    pub agent: Arc<AgentService>,
}

pub fn build(data_dir: &Path) -> Res<Services> {
    std::fs::create_dir_all(data_dir)?;
    let store = EventStore::open(&data_dir.join("events.sqlite"))?;
    let blobs = BlobStore::open(data_dir)?;
    let kernel = Arc::new(Kernel::new(store, blobs, projectors()));
    let vault = Arc::new(TokenVault::new(data_dir.join("secrets").join("nai.token")));
    let accounts = Arc::new(AccountStore::new(
        data_dir.join("secrets").join("accounts.json"),
        vault.clone(),
    ));
    let gallery = Arc::new(GalleryService::new(kernel.clone()));
    let lottery = Arc::new(LotteryService::new(kernel.clone(), gallery.clone()));
    let settings = Arc::new(SettingsService::new(kernel.clone()));
    let logger = AppLogger::new(settings.value_bool("system", "debugMode", false));
    let media = Arc::new(MediaService::new(
        data_dir.join("secrets").join("media_sites.json"),
        settings.clone(),
        logger.clone(),
    ));

    {
        let s = settings.clone();
        lottery.set_default_controls(Arc::new(move || s.section("lottery")));
    }
    {
        let s = settings.clone();
        kernel.blobs.set_thumb_provider(Arc::new(move || {
            (
                s.value_i64("gallery", "thumbSize", 420).max(1) as u32,
                s.value_i64("gallery", "thumbQuality", 82).clamp(1, 100) as u32,
            )
        }));
    }
    let gateway = Arc::new(NaiGateway::new(vault.clone()));
    {
        let s = settings.clone();
        gateway.set_timeout_provider(Arc::new(move || {
            s.value_f64("generation", "timeoutSec", 180.0)
        }));
        let s = settings.clone();
        gateway.set_base_url_provider(Arc::new(move || {
            s.value("account", "gatewayUrl")
                .as_str()
                .unwrap_or("")
                .to_string()
        }));
    }
    {
        let s = settings.clone();
        gateway.set_net_provider(Arc::new(move || NetConfig {
            mode: s
                .value("network", "proxyMode")
                .as_str()
                .unwrap_or("system")
                .to_string(),
            proxy_url: s
                .value("network", "proxyUrl")
                .as_str()
                .unwrap_or("")
                .to_string(),
            connect_timeout: s.value_f64("network", "connectTimeoutSec", 10.0),
        }));
    }
    {
        let s = settings.clone();
        accounts.set_legacy_gateway(Arc::new(move || {
            s.value("account", "gatewayUrl")
                .as_str()
                .unwrap_or("")
                .to_string()
        }));
    }
    let generation = Arc::new(GenerationService::new(
        kernel.clone(),
        gallery.clone(),
        gateway,
        vault,
        accounts,
        settings.clone(),
        logger.clone(),
    ));
    {
        let cancel = generation.cancelled_set();
        let gen = generation.clone();
        kernel.on_purge(Box::new(move |stats| {
            let mut ids = Vec::new();
            {
                let mut guard = cancel.lock().unwrap_or_else(|e| e.into_inner());
                for (id, kind) in &stats.aggregates {
                    if kind == "GenerationJob" {
                        guard.insert(id.clone());
                        ids.push(id.clone());
                    }
                }
            }
            if !ids.is_empty() {
                gen.logger.scoped("generation").debug(
                    "on_purge.cancel_insert",
                    json!({"count": ids.len(), "ids": ids}),
                );
                gen.emit(json!({ "type": "removed", "ids": ids }));
            }
        }));
    }
    let agent = Arc::new(
        AgentService::build(
            data_dir,
            kernel.clone(),
            gallery.clone(),
            generation.clone(),
            media.clone(),
            settings.clone(),
        )
        .map_err(|e| crate::kernel::DomainError::internal(format!("初始化 Agent 失败：{e}")))?,
    );
    Ok(Services {
        data_dir: data_dir.to_path_buf(),
        kernel,
        logger,
        gallery,
        lottery,
        settings,
        generation,
        media,
        agent,
    })
}

/// 启动时的数据准备：空库时从旧版 `ddd/data` 迁入，并保证默认收藏夹存在。
pub fn prepare(services: &Services, legacy_dir: Option<&Path>) -> Res<()> {
    if !services.kernel.store.has_events()? {
        if let Some(dir) = legacy_dir {
            if dir.join("gallery.db").is_file() {
                migrate_legacy(&services.gallery, dir)?;
            }
        }
    }
    ensure_defaults(services)?;
    storage::startup(&services.kernel)
}

/// 保证默认收藏夹和单画师收藏夹存在（启动时、导入数据库后都要补一遍）。
pub fn ensure_defaults(services: &Services) -> Res<()> {
    ensure_default_album(&services.gallery)?;
    ensure_single_artist_album(&services.gallery)?;
    Ok(())
}
