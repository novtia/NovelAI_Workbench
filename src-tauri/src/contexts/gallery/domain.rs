use super::rules::{strip_artist, tag_key};
use crate::kernel::{Aggregate, Core, DomainError, Res};
use crate::util::{get, py_str, take_chars, to_int, truthy};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub const GALLERY_VIEW_ID: &str = "gallery-view";
pub const ARTIST_BASKET_ID: &str = "artist-basket";

pub struct Album {
    core: Core,
    pub name: String,
    pub parent_id: String,
    pub album_kind: String,
    pub meta: Value,
    pub created_at: i64,
    pub sort_order: i64,
    pub deleted: bool,
}

impl Album {
    pub fn register(
        &mut self,
        name: &str,
        created_at: i64,
        sort_order: i64,
        command_id: Option<&str>,
    ) -> Res<()> {
        self.register_with_meta(name, "", "", json!({}), created_at, sort_order, command_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_with_meta(
        &mut self,
        name: &str,
        parent_id: &str,
        album_kind: &str,
        meta: Value,
        created_at: i64,
        sort_order: i64,
        command_id: Option<&str>,
    ) -> Res<()> {
        if self.core.version > 0 && !self.deleted {
            return Err(DomainError::conflict("收藏夹已存在"));
        }
        let name = take_chars(name.trim(), 60);
        if name.is_empty() {
            return Err(DomainError::bad("名称不能为空"));
        }
        let meta_obj = if meta.is_object() { meta } else { json!({}) };
        self.record_with(
            "AlbumRegistered",
            json!({
                "name": name,
                "parentId": parent_id.trim(),
                "albumKind": album_kind.trim(),
                "meta": meta_obj,
                "createdAt": created_at,
                "order": sort_order,
            }),
            command_id,
        );
        Ok(())
    }

    pub fn rename(&mut self, name: &str) -> Res<()> {
        self.ensure_active()?;
        let name = take_chars(name.trim(), 60);
        if name.is_empty() {
            return Err(DomainError::bad("名称不能为空"));
        }
        if name == self.name {
            return Ok(());
        }
        self.record("AlbumRenamed", json!({"name": name}));
        Ok(())
    }

    pub fn move_to(&mut self, parent_id: &str, sort_order: Option<i64>) -> Res<()> {
        self.ensure_active()?;
        let next_parent = parent_id.trim();
        let next_order = sort_order.unwrap_or(self.sort_order);
        if next_parent == self.parent_id && next_order == self.sort_order {
            return Ok(());
        }
        self.record(
            "AlbumMoved",
            json!({"parentId": next_parent, "order": next_order}),
        );
        Ok(())
    }

    pub fn update_meta(&mut self, album_kind: Option<&str>, meta: Option<Value>) -> Res<()> {
        self.ensure_active()?;
        let next_kind = album_kind
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| self.album_kind.clone());
        let next_meta = match meta {
            Some(v) if v.is_object() => v,
            _ => self.meta.clone(),
        };
        if next_kind == self.album_kind && next_meta == self.meta {
            return Ok(());
        }
        self.record(
            "AlbumMetaUpdated",
            json!({"albumKind": next_kind, "meta": next_meta}),
        );
        Ok(())
    }

    pub fn delete(&mut self) -> Res<()> {
        self.ensure_active()?;
        self.record("AlbumDeleted", json!({}));
        Ok(())
    }

    pub fn restore(&mut self) -> Res<()> {
        if self.core.version == 0 {
            return Err(DomainError::not_found("收藏夹不存在"));
        }
        if !self.deleted {
            return Ok(());
        }
        let name = self.name.clone();
        self.record("AlbumRestored", json!({"name": name}));
        Ok(())
    }

    fn ensure_active(&self) -> Res<()> {
        if self.core.version == 0 || self.deleted {
            return Err(DomainError::not_found("收藏夹不存在"));
        }
        Ok(())
    }
}

impl Aggregate for Album {
    const TYPE: &'static str = "Album";
    fn create(id: &str) -> Self {
        Album {
            core: Core::new(id),
            name: String::new(),
            parent_id: String::new(),
            album_kind: String::new(),
            meta: json!({}),
            created_at: 0,
            sort_order: 0,
            deleted: false,
        }
    }
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn on(&mut self, t: &str, p: &Value) {
        match t {
            "AlbumRegistered" => {
                self.name = py_str(get(p, "name"));
                self.parent_id = if truthy(get(p, "parentId")) {
                    py_str(get(p, "parentId"))
                } else {
                    String::new()
                };
                self.album_kind = if truthy(get(p, "albumKind")) {
                    py_str(get(p, "albumKind"))
                } else {
                    String::new()
                };
                self.meta = if get(p, "meta").is_object() {
                    get(p, "meta").clone()
                } else {
                    json!({})
                };
                self.created_at = to_int(get(p, "createdAt")).unwrap_or(0);
                self.sort_order = to_int(get(p, "order")).unwrap_or(0);
                self.deleted = false;
            }
            "AlbumRenamed" => self.name = py_str(get(p, "name")),
            "AlbumMoved" => {
                self.parent_id = if truthy(get(p, "parentId")) {
                    py_str(get(p, "parentId"))
                } else {
                    String::new()
                };
                if let Some(o) = to_int(get(p, "order")) {
                    self.sort_order = o;
                }
            }
            "AlbumMetaUpdated" => {
                if get(p, "albumKind").is_string() {
                    self.album_kind = py_str(get(p, "albumKind"));
                }
                if get(p, "meta").is_object() {
                    self.meta = get(p, "meta").clone();
                }
            }
            "AlbumDeleted" => self.deleted = true,
            "AlbumRestored" => {
                self.deleted = false;
                if truthy(get(p, "name")) {
                    self.name = py_str(get(p, "name"));
                }
            }
            _ => {}
        }
    }
}

pub struct Artwork {
    core: Core,
    pub album_id: String,
    pub added_at: i64,
    pub sort_order: i64,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub hash: String,
    pub thumb_hash: String,
    pub width: Value,
    pub height: Value,
    pub artists: Vec<Value>,
    pub artist_line: String,
    pub params: Value,
    pub deleted: bool,
}

impl Artwork {
    pub fn import(&mut self, data: Value, command_id: Option<&str>) -> Res<()> {
        if self.core.version > 0 && !self.deleted {
            return Err(DomainError::conflict("图片已存在"));
        }
        self.record_with("ArtworkImported", data, command_id);
        Ok(())
    }

    pub fn move_to(&mut self, album_id: &str) -> Res<()> {
        self.ensure_active()?;
        if album_id == self.album_id {
            return Ok(());
        }
        self.record("ArtworkMoved", json!({"albumId": album_id}));
        Ok(())
    }

    pub fn rename(&mut self, name: &str) -> Res<()> {
        self.ensure_active()?;
        let name = take_chars(name.trim(), 120);
        if name.is_empty() {
            return Err(DomainError::bad("文件名不能为空"));
        }
        if name == self.name {
            return Ok(());
        }
        self.record("ArtworkRenamed", json!({"name": name}));
        Ok(())
    }

    pub fn set_order(&mut self, sort_order: i64) -> Res<()> {
        self.ensure_active()?;
        if sort_order == self.sort_order {
            return Ok(());
        }
        self.record("ArtworkReordered", json!({"sortOrder": sort_order}));
        Ok(())
    }

    pub fn delete(&mut self) -> Res<()> {
        self.ensure_active()?;
        let (a, h) = (self.album_id.clone(), self.hash.clone());
        self.record("ArtworkDeleted", json!({"albumId": a, "hash": h}));
        Ok(())
    }

    pub fn restore(&mut self) -> Res<()> {
        if self.core.version == 0 {
            return Err(DomainError::not_found("图片不存在"));
        }
        if !self.deleted {
            return Ok(());
        }
        let (a, h) = (self.album_id.clone(), self.hash.clone());
        self.record("ArtworkRestored", json!({"albumId": a, "hash": h}));
        Ok(())
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "id": self.core.id,
            "albumId": self.album_id,
            "addedAt": self.added_at,
            "sortOrder": self.sort_order,
            "name": self.name,
            "mime": self.mime,
            "size": self.size,
            "hash": self.hash,
            "thumbHash": self.thumb_hash,
            "width": self.width,
            "height": self.height,
            "artists": self.artists,
            "artistLine": self.artist_line,
            "params": self.params,
            "deleted": self.deleted,
            "version": self.core.version,
        })
    }

    fn ensure_active(&self) -> Res<()> {
        if self.core.version == 0 || self.deleted {
            return Err(DomainError::not_found("图片不存在"));
        }
        Ok(())
    }
}

impl Aggregate for Artwork {
    const TYPE: &'static str = "Artwork";
    fn create(id: &str) -> Self {
        Artwork {
            core: Core::new(id),
            album_id: String::new(),
            added_at: 0,
            sort_order: 0,
            name: String::new(),
            mime: String::new(),
            size: 0,
            hash: String::new(),
            thumb_hash: String::new(),
            width: Value::Null,
            height: Value::Null,
            artists: vec![],
            artist_line: String::new(),
            params: json!({}),
            deleted: false,
        }
    }
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn on(&mut self, t: &str, p: &Value) {
        match t {
            "ArtworkImported" => {
                self.album_id = py_str(get(p, "albumId"));
                self.added_at = to_int(get(p, "addedAt")).unwrap_or(0);
                self.sort_order = to_int(get(p, "sortOrder")).unwrap_or(self.added_at);
                self.name = if truthy(get(p, "name")) {
                    py_str(get(p, "name"))
                } else {
                    "image".into()
                };
                self.mime = if truthy(get(p, "mime")) {
                    py_str(get(p, "mime"))
                } else {
                    "application/octet-stream".into()
                };
                self.size = to_int(get(p, "size")).unwrap_or(0);
                self.hash = py_str(get(p, "blobHash"));
                self.thumb_hash = if truthy(get(p, "thumbHash")) {
                    py_str(get(p, "thumbHash"))
                } else {
                    String::new()
                };
                self.width = get(p, "width").clone();
                self.height = get(p, "height").clone();
                self.artists = get(p, "artists").as_array().cloned().unwrap_or_default();
                self.artist_line = if truthy(get(p, "artistLine")) {
                    py_str(get(p, "artistLine"))
                } else {
                    String::new()
                };
                self.params = if get(p, "params").is_object() {
                    get(p, "params").clone()
                } else {
                    json!({})
                };
                self.deleted = false;
            }
            "ArtworkMoved" => self.album_id = py_str(get(p, "albumId")),
            "ArtworkRenamed" => self.name = py_str(get(p, "name")),
            "ArtworkReordered" => {
                if let Some(o) = to_int(get(p, "sortOrder")) {
                    self.sort_order = o;
                }
            }
            "ArtworkDeleted" => self.deleted = true,
            "ArtworkRestored" => self.deleted = false,
            _ => {}
        }
    }
}

/// 项目文本文档节点：用于存放漫画脚本、分镜表、角色设定卡、创作笔记等 Markdown/纯文本内容。
pub struct GalleryDoc {
    core: Core,
    pub album_id: String,
    pub name: String,
    pub doc_type: String,
    pub content: String,
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted: bool,
}

fn normalize_doc_type(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "script" => "script",
        "storyboard" => "storyboard",
        "character" => "character",
        "rule" => "rule",
        _ => "note",
    }
}

impl GalleryDoc {
    pub fn create_doc(
        &mut self,
        album_id: &str,
        name: &str,
        doc_type: &str,
        content: &str,
        now: i64,
        sort_order: i64,
    ) -> Res<()> {
        if self.core.version > 0 && !self.deleted {
            return Err(DomainError::conflict("文档已存在"));
        }
        let name = take_chars(name.trim(), 120);
        if name.is_empty() {
            return Err(DomainError::bad("文档名不能为空"));
        }
        let kind = normalize_doc_type(doc_type);
        self.record(
            "GalleryDocCreated",
            json!({
                "albumId": album_id,
                "name": name,
                "docType": kind,
                "content": content,
                "sortOrder": sort_order,
                "createdAt": now,
                "updatedAt": now,
            }),
        );
        Ok(())
    }

    pub fn update(
        &mut self,
        name: Option<&str>,
        doc_type: Option<&str>,
        content: Option<&str>,
        now: i64,
    ) -> Res<()> {
        self.ensure_active()?;
        let next_name = match name {
            Some(n) => {
                let cleaned = take_chars(n.trim(), 120);
                if cleaned.is_empty() {
                    return Err(DomainError::bad("文档名不能为空"));
                }
                cleaned
            }
            None => self.name.clone(),
        };
        let next_type = doc_type
            .map(|t| normalize_doc_type(t).to_string())
            .unwrap_or_else(|| self.doc_type.clone());
        let next_content = content
            .map(str::to_string)
            .unwrap_or_else(|| self.content.clone());
        if next_name == self.name && next_type == self.doc_type && next_content == self.content {
            return Ok(());
        }
        self.record(
            "GalleryDocUpdated",
            json!({
                "name": next_name,
                "docType": next_type,
                "content": next_content,
                "updatedAt": now,
            }),
        );
        Ok(())
    }

    pub fn move_to(&mut self, album_id: &str, now: i64) -> Res<()> {
        self.ensure_active()?;
        if album_id == self.album_id {
            return Ok(());
        }
        self.record(
            "GalleryDocMoved",
            json!({"albumId": album_id, "updatedAt": now}),
        );
        Ok(())
    }

    pub fn delete(&mut self) -> Res<()> {
        self.ensure_active()?;
        self.record("GalleryDocDeleted", json!({"albumId": self.album_id}));
        Ok(())
    }

    fn ensure_active(&self) -> Res<()> {
        if self.core.version == 0 || self.deleted {
            return Err(DomainError::not_found("文档不存在"));
        }
        Ok(())
    }
}

impl Aggregate for GalleryDoc {
    const TYPE: &'static str = "GalleryDoc";
    fn create(id: &str) -> Self {
        GalleryDoc {
            core: Core::new(id),
            album_id: String::new(),
            name: String::new(),
            doc_type: "note".into(),
            content: String::new(),
            sort_order: 0,
            created_at: 0,
            updated_at: 0,
            deleted: false,
        }
    }
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn on(&mut self, t: &str, p: &Value) {
        match t {
            "GalleryDocCreated" => {
                self.album_id = py_str(get(p, "albumId"));
                self.name = py_str(get(p, "name"));
                self.doc_type = if truthy(get(p, "docType")) {
                    py_str(get(p, "docType"))
                } else {
                    "note".into()
                };
                self.content = get(p, "content")
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                self.sort_order = to_int(get(p, "sortOrder")).unwrap_or(0);
                self.created_at = to_int(get(p, "createdAt")).unwrap_or(0);
                self.updated_at = to_int(get(p, "updatedAt")).unwrap_or(self.created_at);
                self.deleted = false;
            }
            "GalleryDocUpdated" => {
                if truthy(get(p, "name")) {
                    self.name = py_str(get(p, "name"));
                }
                if truthy(get(p, "docType")) {
                    self.doc_type = py_str(get(p, "docType"));
                }
                if let Some(c) = get(p, "content").as_str() {
                    self.content = c.to_string();
                }
                if let Some(u) = to_int(get(p, "updatedAt")) {
                    self.updated_at = u;
                }
            }
            "GalleryDocMoved" => {
                self.album_id = py_str(get(p, "albumId"));
                if let Some(u) = to_int(get(p, "updatedAt")) {
                    self.updated_at = u;
                }
            }
            "GalleryDocDeleted" => self.deleted = true,
            _ => {}
        }
    }
}

/// 图库的全局视图选择：当前收藏夹、选中的测试集、测试生图预设。
pub struct GalleryView {
    core: Core,
    pub album_id: String,
    pub test_set_id: String,
    pub preset_id: String,
}

impl GalleryView {
    pub fn select(&mut self, album_id: &str, test_set_id: &str, preset_id: &str) {
        if self.core.version > 0
            && self.album_id == album_id
            && self.test_set_id == test_set_id
            && self.preset_id == preset_id
        {
            return;
        }
        self.record(
            "GalleryViewSelected",
            json!({"albumId": album_id, "testSetId": test_set_id, "presetId": preset_id}),
        );
    }
}

impl Aggregate for GalleryView {
    const TYPE: &'static str = "GalleryView";
    fn create(id: &str) -> Self {
        GalleryView {
            core: Core::new(id),
            album_id: String::new(),
            test_set_id: String::new(),
            preset_id: String::new(),
        }
    }
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn on(&mut self, t: &str, p: &Value) {
        if t == "GalleryViewSelected" {
            let s = |k: &str| {
                if truthy(get(p, k)) {
                    py_str(get(p, k))
                } else {
                    String::new()
                }
            };
            self.album_id = s("albumId");
            self.test_set_id = s("testSetId");
            self.preset_id = s("presetId");
        }
    }
}

/// 画师串面板：收集的画师，不带权重，按加入顺序，去重。
pub struct ArtistBasket {
    core: Core,
    pub keys: BTreeSet<String>,
}

impl ArtistBasket {
    pub fn add(&mut self, names: &[Value], added_at: i64) {
        let mut fresh: Vec<Value> = Vec::new();
        let mut seen = self.keys.clone();
        for raw in names {
            let text = if truthy(raw) {
                py_str(raw)
            } else {
                String::new()
            };
            let name = take_chars(&strip_artist(&text), 120);
            let key = tag_key(&name);
            if key.is_empty() || seen.contains(&key) {
                continue;
            }
            seen.insert(key.clone());
            fresh.push(json!({"key": key, "name": name}));
        }
        if !fresh.is_empty() {
            self.record(
                "ArtistBasketAdded",
                json!({"items": fresh, "addedAt": added_at}),
            );
        }
    }

    pub fn remove(&mut self, key: &str) {
        let key = tag_key(key);
        if self.keys.contains(&key) {
            self.record("ArtistBasketRemoved", json!({"key": key}));
        }
    }

    pub fn clear(&mut self) {
        if !self.keys.is_empty() {
            self.record("ArtistBasketCleared", json!({}));
        }
    }
}

impl Aggregate for ArtistBasket {
    const TYPE: &'static str = "ArtistBasket";
    fn create(id: &str) -> Self {
        ArtistBasket {
            core: Core::new(id),
            keys: BTreeSet::new(),
        }
    }
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn on(&mut self, t: &str, p: &Value) {
        match t {
            "ArtistBasketAdded" => {
                if let Some(items) = get(p, "items").as_array() {
                    for item in items {
                        let k = if truthy(get(item, "key")) {
                            py_str(get(item, "key"))
                        } else {
                            String::new()
                        };
                        self.keys.insert(k);
                    }
                }
            }
            "ArtistBasketRemoved" => {
                let k = if truthy(get(p, "key")) {
                    py_str(get(p, "key"))
                } else {
                    String::new()
                };
                self.keys.remove(&k);
            }
            "ArtistBasketCleared" => self.keys.clear(),
            _ => {}
        }
    }
}

pub const ARTIST_PROFILE_ID_PREFIX: &str = "artist-profile:";

pub fn artist_profile_aggregate_id(key: &str) -> String {
    format!("{ARTIST_PROFILE_ID_PREFIX}{key}")
}

/// 清洗画师风格标签：trim、去空、不区分大小写去重、限长（≤32字）且最多 24 个。
pub fn normalize_style_tags<I, S>(raw: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in raw {
        let cleaned = take_chars(item.as_ref().trim(), 32);
        if cleaned.is_empty() {
            continue;
        }
        let dedup = cleaned.to_lowercase();
        if !seen.insert(dedup) {
            continue;
        }
        out.push(cleaned);
        if out.len() >= 24 {
            break;
        }
    }
    out
}

/// 单画师风格档案（画师维度）：保存 AI/人工标注的风格标签与自然语言画风描述，跨测试集共享。
pub struct ArtistProfile {
    core: Core,
    pub key: String,
    pub name: String,
    pub tags: Vec<String>,
    pub note: String,
    pub source_artwork_id: String,
    pub updated_at: i64,
}

impl ArtistProfile {
    pub fn set_profile(
        &mut self,
        key: &str,
        name: &str,
        tags: Vec<String>,
        note: &str,
        source_artwork_id: &str,
        updated_at: i64,
    ) -> Res<()> {
        let key = tag_key(key);
        if key.is_empty() {
            return Err(DomainError::bad("画师名不能为空"));
        }
        let clean_name = take_chars(&strip_artist(name.trim()), 120);
        let final_name = if clean_name.is_empty() {
            key.clone()
        } else {
            clean_name
        };
        let clean_tags = normalize_style_tags(tags);
        let clean_note = take_chars(note.trim(), 500);
        let src_id = take_chars(source_artwork_id.trim(), 120);
        if self.core.version > 0
            && self.key == key
            && self.name == final_name
            && self.tags == clean_tags
            && self.note == clean_note
            && (src_id.is_empty() || self.source_artwork_id == src_id)
        {
            return Ok(());
        }
        let next_src = if src_id.is_empty() {
            self.source_artwork_id.clone()
        } else {
            src_id
        };
        self.record(
            "ArtistProfileUpdated",
            json!({
                "key": key,
                "name": final_name,
                "tags": clean_tags,
                "note": clean_note,
                "sourceArtworkId": next_src,
                "updatedAt": updated_at,
            }),
        );
        Ok(())
    }
}

impl Aggregate for ArtistProfile {
    const TYPE: &'static str = "ArtistProfile";
    fn create(id: &str) -> Self {
        let key = id
            .strip_prefix(ARTIST_PROFILE_ID_PREFIX)
            .unwrap_or(id)
            .to_string();
        ArtistProfile {
            core: Core::new(id),
            key,
            name: String::new(),
            tags: Vec::new(),
            note: String::new(),
            source_artwork_id: String::new(),
            updated_at: 0,
        }
    }
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn on(&mut self, t: &str, p: &Value) {
        if t == "ArtistProfileUpdated" {
            if truthy(get(p, "key")) {
                self.key = py_str(get(p, "key"));
            }
            if truthy(get(p, "name")) {
                self.name = py_str(get(p, "name"));
            }
            if let Some(arr) = get(p, "tags").as_array() {
                self.tags = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
            }
            if let Some(n) = get(p, "note").as_str() {
                self.note = n.to_string();
            }
            if let Some(src) = get(p, "sourceArtworkId").as_str() {
                self.source_artwork_id = src.to_string();
            }
            if let Some(u) = to_int(get(p, "updatedAt")) {
                self.updated_at = u;
            }
        }
    }
}
