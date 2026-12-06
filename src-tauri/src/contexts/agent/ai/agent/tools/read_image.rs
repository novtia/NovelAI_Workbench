//! `ReadImage` 工具：允许模型读取任意位置的图片并作为多模态视觉输入查看。
//!
//! 支持来源：
//! - `gallery`：本地图库作品（按 `artwork_id` 或 `artist`）
//! - `basket`：当前「画师串篮子」中画师的代表作（自动从本地图库匹配，优先「单画师」收藏夹）
//! - `blob`：工作台内容寻址哈希（64 位 hex）或 `wb://` / `http://wb.localhost/...` / `/api/...` 地址
//! - `path`：本机任意可读图片文件路径
//! - `url`：远程 `http://` / `https://` 图片地址（复用 `MediaService` 代理）

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::imageops::FilterType;
use image::GenericImageView;
use serde_json::{json, Value};

use crate::assets;
use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::ai::chat::AttachmentBytes;
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::media::service::MediaService;
use crate::contexts::settings::application::SettingsService;
use crate::kernel::blobs::{Bucket, Slot};
use crate::kernel::bus::Kernel;
use crate::util::to_client;

pub const TOOL_NAME: &str = "ReadImage";

const MAX_RAW_BYTES: usize = 25 * 1024 * 1024;
const MAX_SEND_BYTES: usize = 4 * 1024 * 1024;
const MAX_DIMENSION: u32 = 2048;

pub struct ReadImageTool {
    spec: ToolSpec,
    gallery: Arc<GalleryService>,
    settings: Arc<SettingsService>,
    kernel: Arc<Kernel>,
    media: Arc<MediaService>,
    data_dir: PathBuf,
}

impl ReadImageTool {
    pub fn new(
        gallery: Arc<GalleryService>,
        settings: Arc<SettingsService>,
        kernel: Arc<Kernel>,
        media: Arc<MediaService>,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "读取并查看任意位置的图片（模型可直接视觉观察画面内容与画风）。支持：本地图库作品（artwork_id 或 artist）、当前画师串篮子代表作（source=\"basket\"）、工作台图片地址/Blob 哈希（wb:// / /api/blobs/... / 64位哈希）、本机任意图片文件路径（path）、以及远程图片 URL（如 Danbooru 预览图）。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "source": {
                            "type": "string",
                            "enum": ["auto", "gallery", "basket", "blob", "path", "url"],
                            "description": "图片来源，默认 auto（按传入字段自动判断）。"
                        },
                        "artwork_id": {
                            "type": "string",
                            "description": "本地图库作品 ID（可从 GallerySearch 获取）。"
                        },
                        "artist": {
                            "type": "string",
                            "description": "画师名：在 gallery 模式下查找该画师代表作；在 basket 模式下过滤指定画师。"
                        },
                        "blob_hash": {
                            "type": "string",
                            "description": "64 位 SHA-256 哈希，或工作台图片地址（wb://...、http://wb.localhost/...、/api/blobs/...、/api/items/...、/api/agent-media/...）。"
                        },
                        "path": {
                            "type": "string",
                            "description": "本机任意图片文件路径（支持 PNG / JPEG / WebP / GIF / BMP）。"
                        },
                        "url": {
                            "type": "string",
                            "description": "远程图片 http:// 或 https:// URL。"
                        },
                        "site_id": {
                            "type": "string",
                            "description": "读取远程 URL 时可选的媒体站点 ID（如 \"danbooru\" / \"aitag\"），默认 \"danbooru\"。"
                        },
                        "variant": {
                            "type": "string",
                            "enum": ["original", "thumb"],
                            "description": "读取图库作品时选择原图（original）或缩略图（thumb），默认 original。"
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 8,
                            "description": "批量读取（如 basket 或按 artist 查找）时的最大张数，默认 4，上限 8。"
                        }
                    }
                }),
                read_only: true,
                concurrency_safe: true,
            },
            gallery,
            settings,
            kernel,
            media,
            data_dir,
        }
    }

    fn load_gallery_item_image(
        &self,
        item: &Value,
        variant: &str,
    ) -> Result<(AttachmentBytes, Value), String> {
        let id = item["id"].as_str().unwrap_or("").to_string();
        let album_id = item["albumId"].as_str().unwrap_or("").to_string();
        let hash = item["hash"].as_str().unwrap_or("").to_string();
        let thumb_hash = item["thumbHash"].as_str().unwrap_or("").to_string();
        let use_thumb = variant == "thumb" && !thumb_hash.is_empty();
        let digest = if use_thumb { &thumb_hash } else { &hash };
        if digest.is_empty() {
            return Err(format!("作品 {id} 缺少图片哈希"));
        }
        let slot = if use_thumb {
            Slot::thumb(Bucket::Favorites(album_id.clone()))
        } else {
            Slot::image(Bucket::Favorites(album_id.clone()))
        };
        let path = self
            .kernel
            .blobs
            .path_in(&slot, digest)
            .or_else(|| self.kernel.blobs.find(digest))
            .ok_or_else(|| format!("作品 {id} 的图片文件不存在"))?;
        let raw = std::fs::read(&path).map_err(|e| format!("读取图库图片失败：{e}"))?;
        let (att, width, height) = prepare_image_bytes(&raw)?;
        let client_item = to_client(item.clone());
        let preview_url = client_item
            .get(if use_thumb { "thumbUrl" } else { "imageUrl" })
            .or_else(|| client_item.get("thumbUrl"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}/items/{id}/image", assets::base()));
        let meta = json!({
            "source": "gallery",
            "artworkId": id,
            "albumId": album_id,
            "name": item["name"],
            "artists": item["artists"],
            "artistLine": item["artistLine"],
            "styleTags": item["styleTags"],
            "styleNote": item["styleNote"],
            "width": width,
            "height": height,
            "mime": att.mime,
            "url": preview_url,
            "prompt": item["params"]["prompt"],
        });
        Ok((att, meta))
    }

    fn find_artworks_for_artist(&self, artist_name: &str, limit: usize) -> Vec<Value> {
        let needle = artist_name.trim().to_ascii_lowercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // 优先查找用户在「单画师」中指定给工具读取的测试集，其次回退到「单画师」默认收藏夹，再查找其他收藏夹
        let mut album_ids = Vec::new();
        let preferred_test_set = self
            .settings
            .value("gallery", "agentTestSetId")
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        if !preferred_test_set.is_empty() {
            if let Ok(Some(ts)) = self.gallery.get_album(&preferred_test_set) {
                if !ts["deleted"].as_bool().unwrap_or(false) {
                    album_ids.push(preferred_test_set);
                }
            }
        }
        if let Ok(Some(single)) = self.gallery.find_single_artist_album(false) {
            if let Some(id) = single["id"].as_str() {
                if !album_ids.iter().any(|x| x == id) {
                    album_ids.push(id.to_string());
                }
            }
        }
        if let Ok(albums) = self.gallery.list_albums(false) {
            for a in albums {
                if let Some(id) = a["id"].as_str() {
                    if !album_ids.iter().any(|x| x == id) {
                        album_ids.push(id.to_string());
                    }
                }
            }
        }

        for album_id in album_ids {
            let Ok(items) = self.gallery.list_items(&album_id, false, None, 0, "added_desc") else {
                continue;
            };
            for item in items {
                let id = item["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() || seen.contains(&id) {
                    continue;
                }
                let matched = item["artists"]
                    .as_array()
                    .map(|arr| {
                        arr.iter().any(|a| {
                            let s = a.as_str().unwrap_or("").trim().to_ascii_lowercase();
                            s == needle || s.replace('_', " ") == needle.replace('_', " ")
                        })
                    })
                    .unwrap_or(false)
                    || item["artistLine"]
                        .as_str()
                        .map(|s| s.to_ascii_lowercase().contains(&needle))
                        .unwrap_or(false);
                if matched {
                    seen.insert(id);
                    results.push(item);
                    if results.len() >= limit {
                        return results;
                    }
                }
            }
        }
        results
    }

    fn load_blob_or_wb_ref(&self, raw_ref: &str, variant: &str) -> Result<(AttachmentBytes, Value), String> {
        let parsed = parse_wb_or_blob_ref(raw_ref)?;
        match parsed {
            WbRef::Blob(hash) => {
                let p = self
                    .kernel
                    .blobs
                    .find(&hash)
                    .ok_or_else(|| format!("未找到哈希为 {hash} 的工作台图片"))?;
                let raw = std::fs::read(&p).map_err(|e| format!("读取 Blob 图片失败：{e}"))?;
                let (att, width, height) = prepare_image_bytes(&raw)?;
                let url = format!("{}/blobs/{hash}", assets::base());
                Ok((
                    att.clone(),
                    json!({
                        "source": "blob",
                        "blobHash": hash,
                        "width": width,
                        "height": height,
                        "mime": att.mime,
                        "url": url,
                    }),
                ))
            }
            WbRef::GalleryItem { id, thumb } => {
                let item = self
                    .gallery
                    .get_item(&id, false)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("图库作品 {id} 不存在"))?;
                let v = if thumb { "thumb" } else { variant };
                self.load_gallery_item_image(&item, v)
            }
            WbRef::AgentMedia { session_id, file_name } => {
                let p = self
                    .data_dir
                    .join("agent_media")
                    .join(&session_id)
                    .join(&file_name);
                let raw = std::fs::read(&p).map_err(|e| format!("读取会话附件失败：{e}"))?;
                let (att, width, height) = prepare_image_bytes(&raw)?;
                let url = format!("{}/agent-media/{session_id}/{file_name}", assets::base());
                Ok((
                    att.clone(),
                    json!({
                        "source": "agent_media",
                        "sessionId": session_id,
                        "fileName": file_name,
                        "width": width,
                        "height": height,
                        "mime": att.mime,
                        "url": url,
                    }),
                ))
            }
        }
    }

    fn load_local_path(&self, raw_path: &str) -> Result<(AttachmentBytes, Value), String> {
        let trimmed = raw_path.trim().trim_matches('"');
        if trimmed.is_empty() {
            return Err("path 不能为空".into());
        }
        let path = Path::new(trimmed);
        if !path.exists() {
            return Err(format!("文件不存在：{trimmed}"));
        }
        if !path.is_file() {
            return Err(format!("目标不是文件：{trimmed}"));
        }
        let meta_fs = std::fs::metadata(path).map_err(|e| format!("读取文件信息失败：{e}"))?;
        if meta_fs.len() as usize > MAX_RAW_BYTES {
            return Err(format!(
                "图片文件过大（{} MB），超过 25 MB 上限",
                meta_fs.len() / (1024 * 1024)
            ));
        }
        let raw = std::fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
        let (att, width, height) = prepare_image_bytes(&raw)?;
        let file_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok((
            att.clone(),
            json!({
                "source": "path",
                "path": trimmed,
                "name": file_name,
                "width": width,
                "height": height,
                "mime": att.mime,
            }),
        ))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WbRef {
    Blob(String),
    GalleryItem { id: String, thumb: bool },
    AgentMedia { session_id: String, file_name: String },
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_safe_seg(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains('\0')
}

fn parse_wb_or_blob_ref(raw: &str) -> Result<WbRef, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("blob_hash 不能为空".into());
    }
    if is_sha256_hex(s) {
        return Ok(WbRef::Blob(s.to_ascii_lowercase()));
    }
    let path_part = s
        .strip_prefix("http://wb.localhost")
        .or_else(|| s.strip_prefix("https://wb.localhost"))
        .or_else(|| s.strip_prefix("wb://localhost"))
        .or_else(|| s.strip_prefix("wb://"))
        .or_else(|| s.strip_prefix("/api"))
        .unwrap_or(s);
    let path_only = path_part.split('?').next().unwrap_or(path_part);
    let segs: Vec<&str> = path_only.split('/').filter(|p| !p.is_empty()).collect();
    match segs.as_slice() {
        ["blobs", hash] if is_sha256_hex(hash) => Ok(WbRef::Blob(hash.to_ascii_lowercase())),
        ["items", id, which @ ("image" | "thumb")] if !id.is_empty() => Ok(WbRef::GalleryItem {
            id: (*id).to_string(),
            thumb: *which == "thumb",
        }),
        ["agent-media", sid, file] if is_safe_seg(sid) && is_safe_seg(file) => {
            Ok(WbRef::AgentMedia {
                session_id: (*sid).to_string(),
                file_name: (*file).to_string(),
            })
        }
        _ => Err(format!("无法识别的工作台图片地址或哈希：{s}")),
    }
}

fn sniff_image_mime(data: &[u8]) -> Option<&'static str> {
    if data.len() >= 8 && &data[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("image/png")
    } else if data.len() >= 2 && data[0] == 0xff && data[1] == 0xd8 {
        Some("image/jpeg")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else if data.len() >= 6 && (&data[..6] == b"GIF87a" || &data[..6] == b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 2 && &data[..2] == b"BM" {
        Some("image/bmp")
    } else {
        None
    }
}

/// 校验图片合法性、提取尺寸，并对超大图自动等比缩放压缩，避免视觉模型接口超限。
pub(crate) fn prepare_image_bytes(raw: &[u8]) -> Result<(AttachmentBytes, u32, u32), String> {
    if raw.is_empty() {
        return Err("图片内容为空".into());
    }
    if raw.len() > MAX_RAW_BYTES {
        return Err(format!(
            "图片体积过大（{} MB），超过 25 MB 上限",
            raw.len() / (1024 * 1024)
        ));
    }
    let sniffed = sniff_image_mime(raw);
    let img = image::load_from_memory(raw).map_err(|e| format!("无法解码图片文件：{e}"))?;
    let (w, h) = img.dimensions();

    let needs_resize = w > MAX_DIMENSION || h > MAX_DIMENSION;
    let needs_reencode =
        needs_resize || raw.len() > MAX_SEND_BYTES || matches!(sniffed, None | Some("image/bmp"));

    if !needs_reencode {
        let mime = sniffed.unwrap_or("image/png").to_string();
        return Ok((
            AttachmentBytes {
                bytes: raw.to_vec(),
                mime,
                media_role: Some("tool_read".into()),
                source_url: None,
            },
            w,
            h,
        ));
    }

    let resized = if needs_resize {
        img.resize(MAX_DIMENSION, MAX_DIMENSION, FilterType::Lanczos3)
    } else {
        img
    };
    let (rw, rh) = resized.dimensions();
    let rgb = resized.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    encoder
        .encode_image(&rgb)
        .map_err(|e| format!("压缩图片失败：{e}"))?;

    Ok((
        AttachmentBytes {
            bytes: out,
            mime: "image/jpeg".into(),
            media_role: Some("tool_read".into()),
            source_url: None,
        },
        rw,
        rh,
    ))
}

impl Tool for ReadImageTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        if let Some(src) = input.get("source").and_then(Value::as_str) {
            if !matches!(src, "auto" | "gallery" | "basket" | "blob" | "path" | "url") {
                return Err(AppError::Invalid(
                    "ReadImage: `source` 必须是 auto / gallery / basket / blob / path / url".into(),
                ));
            }
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let input = &invocation.input;
            let explicit_source = input
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .trim();
            let artwork_id = input
                .get("artwork_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let artist = input
                .get("artist")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let blob_hash = input
                .get("blob_hash")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let path = input
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let url = input
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let site_id = input
                .get("site_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("danbooru");
            let variant = input
                .get("variant")
                .and_then(Value::as_str)
                .unwrap_or("original");
            let limit = input
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(4)
                .clamp(1, 8) as usize;

            let source = if explicit_source != "auto" {
                explicit_source
            } else if artwork_id.is_some() {
                "gallery"
            } else if blob_hash.is_some() {
                "blob"
            } else if path.is_some() {
                "path"
            } else if url.is_some() {
                "url"
            } else if artist.is_some() {
                "gallery"
            } else {
                "basket"
            };

            match source {
                "gallery" => {
                    if let Some(id) = artwork_id {
                        let item = match self.gallery.get_item(id, false) {
                            Ok(Some(it)) => it,
                            Ok(None) => return Ok(ToolResult::error(format!("图库作品 {id} 不存在"))),
                            Err(e) => return Ok(ToolResult::error(e.to_string())),
                        };
                        match self.load_gallery_item_image(&item, variant) {
                            Ok((att, meta)) => Ok(ToolResult::ok_with_images(
                                json!({ "count": 1, "images": [meta] }),
                                vec![att],
                            )),
                            Err(e) => Ok(ToolResult::error(e)),
                        }
                    } else if let Some(art_name) = artist {
                        let items = self.find_artworks_for_artist(art_name, limit);
                        if items.is_empty() {
                            return Ok(ToolResult::error(format!(
                                "本地图库中未找到画师 `{art_name}` 的作品，可先用 MediaDanbooru 查询该画师预览图 URL 再用 ReadImage(url=...) 查看。"
                            )));
                        }
                        let mut atts = Vec::new();
                        let mut metas = Vec::new();
                        for it in items {
                            if let Ok((att, meta)) = self.load_gallery_item_image(&it, variant) {
                                atts.push(att);
                                metas.push(meta);
                            }
                        }
                        if atts.is_empty() {
                            return Ok(ToolResult::error(format!("画师 `{art_name}` 的图库文件无法读取")));
                        }
                        Ok(ToolResult::ok_with_images(
                            json!({ "artist": art_name, "count": metas.len(), "images": metas }),
                            atts,
                        ))
                    } else {
                        Ok(ToolResult::error(
                            "source=\"gallery\" 需要提供 artwork_id 或 artist",
                        ))
                    }
                }
                "basket" => {
                    let basket = match self.gallery.basket() {
                        Ok(list) => list,
                        Err(e) => return Ok(ToolResult::error(e.to_string())),
                    };
                    if basket.is_empty() {
                        return Ok(ToolResult::error("当前画师串篮子为空，没有可读取的画师参考图。"));
                    }
                    let filter_lower = artist.map(|s| s.to_ascii_lowercase());
                    let mut atts = Vec::new();
                    let mut metas = Vec::new();
                    let mut missing_artists = Vec::new();
                    let mut basket_names = Vec::new();

                    for entry in &basket {
                        let Some(name) = entry.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        basket_names.push(name.to_string());
                        if let Some(ref f) = filter_lower {
                            if !name.to_ascii_lowercase().contains(f) {
                                continue;
                            }
                        }
                        if atts.len() >= limit {
                            continue;
                        }
                        let items = self.find_artworks_for_artist(name, 1);
                        if let Some(it) = items.first() {
                            if let Ok((att, mut meta)) = self.load_gallery_item_image(it, variant) {
                                if let Some(obj) = meta.as_object_mut() {
                                    obj.insert("source".into(), json!("basket"));
                                    obj.insert("basketArtist".into(), json!(name));
                                }
                                atts.push(att);
                                metas.push(meta);
                                continue;
                            }
                        }
                        missing_artists.push(name.to_string());
                    }

                    if atts.is_empty() {
                        return Ok(ToolResult::ok(json!({
                            "count": 0,
                            "basketArtists": basket_names,
                            "missingArtists": missing_artists,
                            "images": [],
                            "note": "画师串篮子中的画师在本地图库均暂无本地作品，可调用 MediaDanbooru(action=\"artist_preview\") 获取远程预览图后再用 ReadImage(url=...) 查看。"
                        })));
                    }

                    Ok(ToolResult::ok_with_images(
                        json!({
                            "count": metas.len(),
                            "basketArtists": basket_names,
                            "missingArtists": missing_artists,
                            "images": metas,
                        }),
                        atts,
                    ))
                }
                "blob" => {
                    let Some(r) = blob_hash else {
                        return Ok(ToolResult::error("source=\"blob\" 需要提供 blob_hash"));
                    };
                    match self.load_blob_or_wb_ref(r, variant) {
                        Ok((att, meta)) => Ok(ToolResult::ok_with_images(
                            json!({ "count": 1, "images": [meta] }),
                            vec![att],
                        )),
                        Err(e) => Ok(ToolResult::error(e)),
                    }
                }
                "path" => {
                    let Some(p) = path else {
                        return Ok(ToolResult::error("source=\"path\" 需要提供 path"));
                    };
                    match self.load_local_path(p) {
                        Ok((att, meta)) => Ok(ToolResult::ok_with_images(
                            json!({ "count": 1, "images": [meta] }),
                            vec![att],
                        )),
                        Err(e) => Ok(ToolResult::error(e)),
                    }
                }
                "url" => {
                    let Some(u) = url else {
                        return Ok(ToolResult::error("source=\"url\" 需要提供 url"));
                    };
                    if !(u.starts_with("http://") || u.starts_with("https://")) {
                        return Ok(ToolResult::error("url 必须以 http:// 或 https:// 开头"));
                    }
                    let (raw, _ct) = match self.media.fetch_remote_bytes(None, site_id, u).await {
                        Ok(res) => res,
                        Err(e) => return Ok(ToolResult::error(format!("拉取远程图片失败：{}", e.message))),
                    };
                    match prepare_image_bytes(&raw) {
                        Ok((mut att, width, height)) => {
                            att.source_url = Some(u.to_string());
                            let meta = json!({
                                "source": "url",
                                "url": u,
                                "width": width,
                                "height": height,
                                "mime": att.mime,
                            });
                            Ok(ToolResult::ok_with_images(
                                json!({ "count": 1, "images": [meta] }),
                                vec![att],
                            ))
                        }
                        Err(e) => Ok(ToolResult::error(e)),
                    }
                }
                _ => Ok(ToolResult::error("未知图片读取来源")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    fn make_png(w: u32, h: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(w, h, Rgba([120, 180, 220, 255]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    #[test]
    fn parse_wb_refs_handles_all_formats() {
        let hash = "a".repeat(64);
        assert_eq!(parse_wb_or_blob_ref(&hash).unwrap(), WbRef::Blob(hash.clone()));
        assert_eq!(
            parse_wb_or_blob_ref(&format!("http://wb.localhost/blobs/{hash}")).unwrap(),
            WbRef::Blob(hash.clone())
        );
        assert_eq!(
            parse_wb_or_blob_ref(&format!("/api/blobs/{hash}")).unwrap(),
            WbRef::Blob(hash)
        );
        assert_eq!(
            parse_wb_or_blob_ref("wb://localhost/items/art-123/thumb").unwrap(),
            WbRef::GalleryItem {
                id: "art-123".into(),
                thumb: true
            }
        );
        assert_eq!(
            parse_wb_or_blob_ref("/api/agent-media/s1/pic.png").unwrap(),
            WbRef::AgentMedia {
                session_id: "s1".into(),
                file_name: "pic.png".into()
            }
        );
        assert!(parse_wb_or_blob_ref("/api/agent-media/../evil/pic.png").is_err());
    }

    #[test]
    fn prepare_image_keeps_small_png_and_resizes_large_image() {
        let small = make_png(128, 96);
        let (att, w, h) = prepare_image_bytes(&small).unwrap();
        assert_eq!((w, h), (128, 96));
        assert_eq!(att.mime, "image/png");

        let large = make_png(2600, 1300);
        let (att2, w2, h2) = prepare_image_bytes(&large).unwrap();
        assert_eq!((w2, h2), (2048, 1024));
        assert_eq!(att2.mime, "image/jpeg");
    }
}
