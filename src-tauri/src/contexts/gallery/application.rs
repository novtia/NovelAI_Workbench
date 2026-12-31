use super::domain::{
    artist_profile_aggregate_id, Album, ArtistBasket, ArtistProfile, Artwork, GalleryDoc,
    GalleryView, ARTIST_BASKET_ID, GALLERY_VIEW_ID,
};
use super::projectors::{album_row, artist_profile_row, artwork_row, doc_row};
use super::rules::{
    extract_artists, is_single_artist_album, is_test_set_album, is_test_set_id, strip_artist,
    tag_key, unique_artist_keys, COMIC_PROJECT_KIND, SINGLE_ARTIST_ALBUM_ID,
    SINGLE_ARTIST_ALBUM_NAME, SINGLE_ARTIST_IMPORT_ERROR, TEST_SET_ID_PREFIX,
};
use crate::kernel::blobs::{file_ext, gallery_target, png_size, sniff_mime, Bucket, Slot};
use crate::kernel::bus::Kernel;
use crate::kernel::clock::{new_id, now_ms};
use crate::kernel::hashes::sha256_bytes;
use crate::kernel::purge::{plan_job_items, Purge};
use crate::kernel::{Aggregate, DomainError, Res};
use crate::util::{get, has_value, py_str, take_chars, to_int, truthy};
use rusqlite::params;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct SingleArtistTarget {
    pub key: String,
    pub name: String,
    pub artwork_id: String,
    pub album_id: String,
    pub hash: String,
    pub thumb_hash: String,
    pub style_tags: Vec<String>,
    pub style_note: String,
    pub is_tagged: bool,
}

pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars().count() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 自然文件名比较（支持 `P01 < P02 < P09 < P10 < P12`，相同前缀的页码会相邻排列）。
fn natural_name_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(&ac), Some(&bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut a_num = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        a_num.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut b_num = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        b_num.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let a_trim = a_num.trim_start_matches('0');
                let b_trim = b_num.trim_start_matches('0');
                let ord = a_trim
                    .len()
                    .cmp(&b_trim.len())
                    .then_with(|| a_trim.cmp(b_trim));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(&ac), Some(&bc)) => {
                let ord = ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

pub struct GalleryService {
    pub k: Arc<Kernel>,
}

pub struct ImportOptions<'a> {
    pub thumb: Option<&'a [u8]>,
    pub command_id: Option<&'a str>,
    pub item_id: Option<&'a str>,
}

impl GalleryService {
    pub fn new(k: Arc<Kernel>) -> Self {
        GalleryService { k }
    }

    pub fn list_albums(&self, include_deleted: bool) -> Res<Vec<Value>> {
        let mut sql = String::from(
            "SELECT a.*,
                (SELECT COUNT(*) FROM projections_artworks i WHERE i.album_id = a.id AND i.deleted = 0) AS count,
                (SELECT COUNT(*) FROM projections_gallery_docs d WHERE d.album_id = a.id AND d.deleted = 0) AS doc_count,
                (SELECT COUNT(*) FROM projections_albums c WHERE c.parent_id = a.id AND c.deleted = 0) AS child_count
             FROM projections_albums a",
        );
        if !include_deleted {
            sql.push_str(" WHERE a.deleted = 0");
        }
        sql.push_str(" ORDER BY a.sort_order ASC, a.created_at ASC");
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| album_row(r, Some(r.get::<_, i64>("count")?)))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_album(&self, album_id: &str) -> Res<Option<Value>> {
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare(
            "SELECT a.*,
                (SELECT COUNT(*) FROM projections_artworks i WHERE i.album_id = a.id AND i.deleted = 0) AS count,
                (SELECT COUNT(*) FROM projections_gallery_docs d WHERE d.album_id = a.id AND d.deleted = 0) AS doc_count,
                (SELECT COUNT(*) FROM projections_albums c WHERE c.parent_id = a.id AND c.deleted = 0) AS child_count
             FROM projections_albums a WHERE a.id=?1",
        )?;
        let mut rows = stmt.query_map(params![album_id], |r| {
            album_row(r, Some(r.get::<_, i64>("count")?))
        })?;
        match rows.next() {
            Some(r) => Ok(Some(r?)),
            None => Ok(None),
        }
    }

    /// 返回指定 ID 对应的未删除漫画项目（`kind == "comicProject"`）；不存在或已删除则返回 `Ok(None)`。
    pub fn get_active_comic_project(&self, project_id: &str) -> Res<Option<Value>> {
        let pid = project_id.trim();
        if pid.is_empty() {
            return Ok(None);
        }
        let Some(album) = self.get_album(pid)? else {
            return Ok(None);
        };
        if album["deleted"].as_bool().unwrap_or(false) {
            return Ok(None);
        }
        if album["kind"].as_str() != Some(COMIC_PROJECT_KIND) {
            return Ok(None);
        }
        Ok(Some(album))
    }

    /// 判断目标目录 `album_id` 是否属于项目 `project_id` 自身或其任意后代子目录。
    pub fn is_album_within_project(&self, album_id: &str, project_id: &str) -> Res<bool> {
        let aid = album_id.trim();
        let pid = project_id.trim();
        if aid.is_empty() || pid.is_empty() {
            return Ok(false);
        }
        let Some(root) = self.get_album(pid)? else {
            return Ok(false);
        };
        if root["deleted"].as_bool().unwrap_or(false) {
            return Ok(false);
        }
        if aid == pid {
            return Ok(true);
        }
        let mut cursor = aid.to_string();
        for _ in 0..32 {
            let Some(album) = self.get_album(&cursor)? else {
                return Ok(false);
            };
            if album["deleted"].as_bool().unwrap_or(false) {
                return Ok(false);
            }
            let parent = album["parentId"].as_str().unwrap_or("").trim();
            if parent.is_empty() {
                return Ok(false);
            }
            if parent == pid {
                return Ok(true);
            }
            cursor = parent.to_string();
        }
        Ok(false)
    }

    /// 向上查找 `album_id` 所属的漫画项目根 ID（含自身就是漫画项目的情况）；
    /// 若不属于任何未删除漫画项目则返回 `Ok(None)`。
    pub fn find_owning_comic_project_id(&self, album_id: &str) -> Res<Option<String>> {
        let mut cursor = album_id.trim().to_string();
        if cursor.is_empty() {
            return Ok(None);
        }
        for _ in 0..32 {
            let Some(album) = self.get_album(&cursor)? else {
                return Ok(None);
            };
            if album["deleted"].as_bool().unwrap_or(false) {
                return Ok(None);
            }
            if album["kind"].as_str() == Some(COMIC_PROJECT_KIND) {
                return Ok(Some(cursor));
            }
            let parent = album["parentId"].as_str().unwrap_or("").trim();
            if parent.is_empty() {
                return Ok(None);
            }
            cursor = parent.to_string();
        }
        Ok(None)
    }

    /// 递归收集指定漫画项目（含根目录及其所有未删除子目录）下全部 `docType == "rule"` 的项目规则文档。
    /// 返回项在标准文档字段外额外附带 `folderPath`（相对项目根的路径，项目根为空串）。
    pub fn list_project_rule_docs(&self, project_id: &str) -> Res<Vec<Value>> {
        let pid = project_id.trim();
        if pid.is_empty() {
            return Ok(Vec::new());
        }
        let albums: Vec<Value> = self
            .list_albums(false)?
            .into_iter()
            .filter(|a| !is_test_set_album(Some(a)))
            .collect();
        if !albums.iter().any(|a| a["id"].as_str() == Some(pid)) {
            return Ok(Vec::new());
        }
        fn collect(
            svc: &GalleryService,
            album_id: &str,
            rel_path: &str,
            all: &[Value],
            depth: usize,
            out: &mut Vec<Value>,
        ) {
            if depth > 16 {
                return;
            }
            if let Ok(docs) = svc.list_docs(album_id) {
                for mut d in docs {
                    if d["docType"].as_str() == Some("rule") {
                        if let Some(obj) = d.as_object_mut() {
                            obj.insert("folderPath".into(), json!(rel_path));
                        }
                        out.push(d);
                    }
                }
            }
            for child in all {
                if child["parentId"].as_str() == Some(album_id) {
                    if let Some(cid) = child["id"].as_str() {
                        let cname = child["name"].as_str().unwrap_or("");
                        let next_path = if rel_path.is_empty() {
                            cname.to_string()
                        } else {
                            format!("{rel_path}/{cname}")
                        };
                        collect(svc, cid, &next_path, all, depth + 1, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        collect(self, pid, "", &albums, 0, &mut out);
        Ok(out)
    }

    pub fn active_album_count(&self) -> Res<i64> {
        let conn = self.k.store.connect()?;
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM projections_albums WHERE deleted=0 AND parent_id='' AND id NOT LIKE ?1",
            params![format!("{TEST_SET_ID_PREFIX}%")],
            |r| r.get(0),
        )?)
    }

    pub fn find_single_artist_album(&self, include_deleted: bool) -> Res<Option<Value>> {
        let mut live: Option<Value> = None;
        let mut dead: Option<Value> = None;
        for album in self.list_albums(include_deleted)? {
            if !is_single_artist_album(Some(&album)) {
                continue;
            }
            if album["deleted"].as_bool().unwrap_or(false) {
                if dead.is_none() {
                    dead = Some(album);
                }
            } else {
                live = Some(album);
                break;
            }
        }
        Ok(live.or(dead))
    }

    /// 图库全局视图选择；已删除的收藏夹或测试集会被忽略。
    pub fn view(&self) -> Res<Value> {
        let conn = self.k.store.connect()?;
        let row: Option<(String, String, String, i64)> = conn
            .query_row(
                "SELECT album_id, test_set_id, preset_id, version FROM projections_gallery_view WHERE id=?1",
                params![GALLERY_VIEW_ID],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        let (mut album_id, mut test_set_id, preset_id, version) = row.unwrap_or_default();
        if !album_id.is_empty() {
            let album = self.get_album(&album_id)?;
            let bad = match &album {
                None => true,
                Some(a) => a["deleted"].as_bool().unwrap_or(false) || is_test_set_album(Some(a)),
            };
            if bad {
                album_id.clear();
            }
        } else {
            album_id.clear();
        }
        if !test_set_id.is_empty() {
            let ts = self.get_album(&test_set_id)?;
            let bad = match &ts {
                None => true,
                Some(a) => a["deleted"].as_bool().unwrap_or(false) || !is_test_set_album(Some(a)),
            };
            if bad {
                test_set_id.clear();
            }
        }
        Ok(
            json!({"albumId": album_id, "testSetId": test_set_id, "presetId": preset_id, "version": version}),
        )
    }

    pub fn select_view(&self, data: &Value) -> Res<Value> {
        let current = self.view()?;
        let pick = |key: &str| -> String {
            if has_value(data, key) {
                py_str(get(data, key))
            } else {
                current[key].as_str().unwrap_or("").to_string()
            }
        };
        let album_id = pick("albumId");
        let test_set_id = pick("testSetId");
        let preset_id = pick("presetId");
        let mut agg: GalleryView = self.k.load(GALLERY_VIEW_ID)?;
        agg.select(&album_id, &test_set_id, &take_chars(&preset_id, 64));
        self.k.commit(&mut agg, None)?;
        self.view()
    }

    pub fn basket(&self) -> Res<Vec<Value>> {
        let conn = self.k.store.connect()?;
        let profiles = Self::load_profile_map(&conn)?;
        let mut stmt = conn.prepare(
            "SELECT key, name, added_at FROM projections_artist_basket ORDER BY sort_order ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (key, name, added_at) = r?;
            let (style_tags, style_note) = profiles.get(&key).cloned().unwrap_or_default();
            out.push(json!({
                "key": key,
                "name": name,
                "addedAt": added_at,
                "styleTags": style_tags,
                "styleNote": style_note,
            }));
        }
        Ok(out)
    }

    fn load_profile_map(conn: &rusqlite::Connection) -> Res<HashMap<String, (Vec<String>, String)>> {
        let mut stmt = conn.prepare(
            "SELECT key, tags_json, note FROM projections_artist_profiles",
        )?;
        let rows = stmt.query_map([], |r| {
            let key: String = r.get(0)?;
            let raw_tags: String = r.get::<_, Option<String>>(1)?.unwrap_or_else(|| "[]".into());
            let note: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let tags: Vec<String> = serde_json::from_str(&raw_tags).unwrap_or_default();
            Ok((key, (tags, note)))
        })?;
        let mut map = HashMap::new();
        for r in rows {
            let (k, v) = r?;
            map.insert(k, v);
        }
        Ok(map)
    }

    fn attach_style_profile(
        item: &mut Value,
        profiles: &HashMap<String, (Vec<String>, String)>,
        allow_single_artist_profile: bool,
    ) {
        if allow_single_artist_profile {
            let keys = unique_artist_keys(item.get("artists").unwrap_or(&Value::Null));
            if keys.len() == 1 {
                if let Some((tags, note)) = profiles.get(&keys[0]) {
                    item["styleTags"] = json!(tags);
                    item["styleNote"] = json!(note);
                    return;
                }
            }
        }
        item["styleTags"] = json!([]);
        item["styleNote"] = json!("");
    }

    pub fn list_artist_profiles(&self) -> Res<Vec<Value>> {
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare(
            "SELECT key, name, tags_json, note, source_artwork_id, updated_at, version
             FROM projections_artist_profiles
             ORDER BY updated_at DESC, key ASC",
        )?;
        let rows = stmt.query_map([], artist_profile_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_artist_profile(&self, artist: &str) -> Res<Option<Value>> {
        let key = tag_key(artist);
        if key.is_empty() {
            return Ok(None);
        }
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare(
            "SELECT key, name, tags_json, note, source_artwork_id, updated_at, version
             FROM projections_artist_profiles WHERE key=?1",
        )?;
        let mut rows = stmt.query_map(params![key], artist_profile_row)?;
        match rows.next() {
            Some(r) => Ok(Some(r?)),
            None => Ok(None),
        }
    }

    pub fn set_artist_profile(
        &self,
        name: &str,
        tags: Vec<String>,
        note: &str,
        source_artwork_id: &str,
    ) -> Res<Value> {
        let clean_name = strip_artist(name.trim());
        let key = tag_key(&clean_name);
        if key.is_empty() {
            return Err(DomainError::bad("画师名不能为空"));
        }
        let agg_id = artist_profile_aggregate_id(&key);
        let mut agg: ArtistProfile = self.k.load(&agg_id)?;
        agg.set_profile(&key, &clean_name, tags, note, source_artwork_id, now_ms())?;
        self.k.commit(&mut agg, None)?;
        self.get_artist_profile(&key)?.ok_or_else(|| {
            DomainError::internal("画师风格档案保存后读取失败")
        })
    }

    /// 列出「单画师」收藏夹中的所有唯一画师，解析出优先图片（优先 `preferred_test_set_id` 皮肤，缺失回退默认集）与当前打标状态。
    pub fn list_single_artist_targets(
        &self,
        preferred_test_set_id: Option<&str>,
    ) -> Res<Vec<SingleArtistTarget>> {
        let Some(single_album) = self.find_single_artist_album(false)? else {
            return Ok(Vec::new());
        };
        let single_id = single_album["id"].as_str().unwrap_or("").to_string();
        if single_id.is_empty() {
            return Ok(Vec::new());
        }
        let base_items = self.list_items(&single_id, false, None, 0, "added_desc")?;
        let mut skin_by_key: HashMap<String, Value> = HashMap::new();
        if let Some(ts_id) = preferred_test_set_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(Some(ts_album)) = self.get_album(ts_id) {
                if !ts_album["deleted"].as_bool().unwrap_or(false) {
                    if let Ok(skin_items) = self.list_items(ts_id, false, None, 0, "added_desc") {
                        for it in skin_items {
                            let name = it["artists"]
                                .as_array()
                                .and_then(|a| a.first())
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let key = tag_key(name);
                            if !key.is_empty() {
                                skin_by_key.entry(key).or_insert(it);
                            }
                        }
                    }
                }
            }
        }

        let conn = self.k.store.connect()?;
        let profiles = Self::load_profile_map(&conn)?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for base in base_items {
            let name = base["artists"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let key = tag_key(&name);
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            let chosen = skin_by_key.get(&key).unwrap_or(&base);
            let (style_tags, style_note) = profiles.get(&key).cloned().unwrap_or_default();
            let is_tagged = !style_tags.is_empty() || !style_note.trim().is_empty();
            out.push(SingleArtistTarget {
                key,
                name,
                artwork_id: chosen["id"].as_str().unwrap_or("").to_string(),
                album_id: chosen["albumId"].as_str().unwrap_or("").to_string(),
                hash: chosen["hash"].as_str().unwrap_or("").to_string(),
                thumb_hash: chosen["thumbHash"].as_str().unwrap_or("").to_string(),
                style_tags,
                style_note,
                is_tagged,
            });
        }
        Ok(out)
    }

    pub fn basket_add(&self, names: &Value) -> Res<Vec<Value>> {
        let Some(list) = names.as_array() else {
            return Err(DomainError::bad("names 必须是数组"));
        };
        let mut agg: ArtistBasket = self.k.load(ARTIST_BASKET_ID)?;
        agg.add(list, now_ms());
        self.k.commit(&mut agg, None)?;
        self.basket()
    }

    pub fn basket_remove(&self, key: &str) -> Res<Vec<Value>> {
        let mut agg: ArtistBasket = self.k.load(ARTIST_BASKET_ID)?;
        agg.remove(key);
        self.k.commit(&mut agg, None)?;
        self.basket()
    }

    pub fn basket_clear(&self) -> Res<Vec<Value>> {
        let mut agg: ArtistBasket = self.k.load(ARTIST_BASKET_ID)?;
        agg.clear();
        self.k.commit(&mut agg, None)?;
        self.basket()
    }

    pub fn create_test_set(&self, name: &str) -> Res<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(DomainError::bad("测试集名称不能为空"));
        }
        if name == SINGLE_ARTIST_ALBUM_NAME {
            return Err(DomainError::bad("「单画师」为系统收藏夹名称"));
        }
        self.assert_test_set_name_free(name, None)?;
        self.create_album(
            name,
            Some(&format!("{TEST_SET_ID_PREFIX}{}", new_id())),
            false,
            true,
        )
    }

    fn assert_test_set_name_free(&self, name: &str, except_id: Option<&str>) -> Res<()> {
        for album in self.list_albums(false)? {
            if Some(album["id"].as_str().unwrap_or("")) == except_id
                || !is_test_set_album(Some(&album))
            {
                continue;
            }
            if album["name"].as_str() == Some(name) {
                return Err(DomainError::conflict("已有同名测试集"));
            }
        }
        Ok(())
    }

    pub fn create_album(
        &self,
        name: &str,
        album_id: Option<&str>,
        system: bool,
        test_set: bool,
    ) -> Res<Value> {
        self.create_album_ex(name, "", "", json!({}), album_id, system, test_set)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_album_ex(
        &self,
        name: &str,
        parent_id: &str,
        album_kind: &str,
        meta: Value,
        album_id: Option<&str>,
        system: bool,
        test_set: bool,
    ) -> Res<Value> {
        let name = name.trim();
        let parent_id = parent_id.trim();
        let album_kind = album_kind.trim();
        let album_id = match album_id {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => new_id(),
        };
        if !valid_id(&album_id) {
            return Err(DomainError::bad("无效的收藏夹 id"));
        }
        if is_test_set_id(&album_id) && !test_set {
            return Err(DomainError::bad("无效的收藏夹 id"));
        }
        let reserved = name == SINGLE_ARTIST_ALBUM_NAME || album_id == SINGLE_ARTIST_ALBUM_ID;
        if reserved && !system {
            return Err(DomainError::bad("「单画师」为系统收藏夹"));
        }
        if reserved && self.find_single_artist_album(false)?.is_some() {
            return Err(DomainError::conflict("「单画师」收藏夹已存在"));
        }
        if !parent_id.is_empty() {
            if parent_id == album_id {
                return Err(DomainError::bad("目录不能以自身为父目录"));
            }
            let parent = self
                .get_album(parent_id)?
                .filter(|p| !p["deleted"].as_bool().unwrap_or(false))
                .ok_or_else(|| DomainError::not_found("父目录不存在"))?;
            if is_single_artist_album(Some(&parent)) || is_test_set_album(Some(&parent)) {
                return Err(DomainError::bad("「单画师」与测试集不支持创建子目录"));
            }
            if album_kind == COMIC_PROJECT_KIND {
                return Err(DomainError::bad("漫画项目必须位于顶层目录"));
            }
        }
        let created = now_ms();
        let mut album: Album = self.k.load(&album_id)?;
        album.register_with_meta(name, parent_id, album_kind, meta, created, created, None)?;
        self.k.commit(
            &mut album,
            Some(&format!("album.register:{album_id}:{created}")),
        )?;
        let mut found = self
            .get_album(&album_id)?
            .ok_or_else(|| DomainError::internal("创建失败"))?;
        found["count"] = json!(0);
        Ok(found)
    }

    pub fn create_comic_project(
        &self,
        name: &str,
        description: &str,
        reading_direction: &str,
        with_template: bool,
    ) -> Res<Value> {
        let dir = match reading_direction.trim().to_ascii_lowercase().as_str() {
            "ltr" => "ltr",
            "webtoon" => "webtoon",
            _ => "rtl",
        };
        let meta = json!({
            "description": take_chars(description.trim(), 500),
            "readingDirection": dir,
        });
        let project =
            self.create_album_ex(name, "", COMIC_PROJECT_KIND, meta, None, false, false)?;
        let project_id = project["id"].as_str().unwrap_or("").to_string();
        let mut folders = Map::new();
        if with_template && !project_id.is_empty() {
            let chars = self.create_album_ex("角色设定", &project_id, "", json!({}), None, false, false)?;
            let scripts = self.create_album_ex("脚本分镜", &project_id, "", json!({}), None, false, false)?;
            let ch1 = self.create_album_ex("第01话", &project_id, "", json!({}), None, false, false)?;
            let ch1_id = ch1["id"].as_str().unwrap_or("").to_string();
            let raw = self.create_album_ex("原图", &ch1_id, "", json!({}), None, false, false)?;
            let typeset = self.create_album_ex("嵌字成图", &ch1_id, "", json!({}), None, false, false)?;
            folders.insert("characters".into(), chars);
            folders.insert("scripts".into(), scripts);
            folders.insert("chapter01".into(), ch1);
            folders.insert("chapter01Raw".into(), raw);
            folders.insert("chapter01Typeset".into(), typeset);
        }
        let refreshed = self.get_album(&project_id)?.unwrap_or(project);
        Ok(json!({
            "album": refreshed,
            "folders": folders,
        }))
    }

    pub fn move_album(
        &self,
        album_id: &str,
        new_parent_id: &str,
        sort_order: Option<i64>,
    ) -> Res<Value> {
        let current = self
            .get_album(album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目录不存在"))?;
        if is_single_artist_album(Some(&current)) || is_test_set_album(Some(&current)) {
            return Err(DomainError::bad("系统收藏夹不可移动"));
        }
        let target_parent = new_parent_id.trim();
        if !target_parent.is_empty() {
            if target_parent == album_id {
                return Err(DomainError::bad("不能将目录移动到自身内部"));
            }
            if current["kind"].as_str() == Some(COMIC_PROJECT_KIND) {
                return Err(DomainError::bad("漫画项目根目录不可移入其他目录"));
            }
            let parent = self
                .get_album(target_parent)?
                .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
                .ok_or_else(|| DomainError::not_found("目标父目录不存在"))?;
            if is_single_artist_album(Some(&parent)) || is_test_set_album(Some(&parent)) {
                return Err(DomainError::bad("不能移入「单画师」或测试集"));
            }
            // 祖先环检测：从 target_parent 一路向上检查，确保不会遇到 album_id
            let mut cursor = parent["parentId"].as_str().unwrap_or("").to_string();
            let mut hops = 0usize;
            while !cursor.is_empty() && hops < 64 {
                if cursor == album_id {
                    return Err(DomainError::bad("不能将目录移动到自身的子目录中"));
                }
                cursor = self
                    .get_album(&cursor)?
                    .and_then(|a| a["parentId"].as_str().map(str::to_string))
                    .unwrap_or_default();
                hops += 1;
            }
        }
        let mut album: Album = self.k.load(album_id)?;
        album.move_to(target_parent, sort_order)?;
        self.k.commit(&mut album, None)?;
        self.get_album(album_id)?
            .ok_or_else(|| DomainError::not_found("目录不存在"))
    }

    pub fn update_album_meta(
        &self,
        album_id: &str,
        album_kind: Option<&str>,
        meta: Option<Value>,
    ) -> Res<Value> {
        let current = self
            .get_album(album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目录不存在"))?;
        if is_single_artist_album(Some(&current)) || is_test_set_album(Some(&current)) {
            return Err(DomainError::bad("系统收藏夹不可修改项目属性"));
        }
        if let Some(k) = album_kind {
            if k.trim() == COMIC_PROJECT_KIND
                && !current["parentId"].as_str().unwrap_or("").is_empty()
            {
                return Err(DomainError::bad("仅顶层目录可标记为漫画项目"));
            }
        }
        let merged_meta = match meta {
            Some(Value::Object(patch)) => {
                let mut base = current["meta"].as_object().cloned().unwrap_or_default();
                for (k, v) in patch {
                    base.insert(k, v);
                }
                Some(Value::Object(base))
            }
            _ => None,
        };
        let mut album: Album = self.k.load(album_id)?;
        album.update_meta(album_kind, merged_meta)?;
        self.k.commit(&mut album, None)?;
        self.get_album(album_id)?
            .ok_or_else(|| DomainError::not_found("目录不存在"))
    }

    fn collect_descendant_album_ids(&self, root_id: &str) -> Res<Vec<String>> {
        let all = self.list_albums(true)?;
        let mut out = vec![root_id.to_string()];
        let mut idx = 0;
        while idx < out.len() {
            let cur = out[idx].clone();
            idx += 1;
            for a in &all {
                if a["parentId"].as_str() == Some(cur.as_str()) {
                    if let Some(cid) = a["id"].as_str() {
                        if !out.iter().any(|x| x == cid) {
                            out.push(cid.to_string());
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn rename_album(&self, album_id: &str, name: &str) -> Res<Value> {
        let current = self.get_album(album_id)?;
        let live = match &current {
            Some(c) if !c["deleted"].as_bool().unwrap_or(false) => c,
            _ => return Err(DomainError::not_found("收藏夹不存在")),
        };
        if is_single_artist_album(Some(live)) {
            return Err(DomainError::bad("系统收藏夹不可重命名"));
        }
        let name = name.trim();
        if name == SINGLE_ARTIST_ALBUM_NAME {
            return Err(DomainError::bad("「单画师」为系统收藏夹名称"));
        }
        if is_test_set_album(Some(live)) {
            self.assert_test_set_name_free(name, Some(album_id))?;
        }
        let mut album: Album = self.k.load(album_id)?;
        album.rename(name)?;
        self.k.commit(&mut album, None)?;
        self.get_album(album_id)?
            .ok_or_else(|| DomainError::not_found("收藏夹不存在"))
    }

    pub fn delete_album(&self, album_id: &str) -> Res<()> {
        let current = self.get_album(album_id)?;
        if is_single_artist_album(current.as_ref()) {
            return Err(DomainError::bad("系统收藏夹不可删除"));
        }
        let is_root = current
            .as_ref()
            .and_then(|c| c["parentId"].as_str())
            .unwrap_or("")
            .is_empty();
        if is_root && !is_test_set_album(current.as_ref()) && self.active_album_count()? <= 1 {
            return Err(DomainError::bad("至少保留一个顶层收藏夹"));
        }
        let all_ids = self.collect_descendant_album_ids(album_id)?;
        let mut plan = Purge::default();
        {
            let conn = self.k.store.connect()?;
            for aid in &all_ids {
                plan.drop_aggregate(aid);
                for deleted in [false, true] {
                    for id in self.item_ids(aid, deleted)? {
                        plan.drop_aggregate(&id);
                    }
                    for did in self.doc_ids(aid, deleted)? {
                        plan.drop_aggregate(&did);
                    }
                }
                self.plan_jobs_for_album(&conn, aid, &mut plan)?;
            }
        }
        self.k.purge(&plan)?;
        self.k.blobs.prune_dirs();
        Ok(())
    }

    pub fn restore_album(&self, album_id: &str) -> Res<Value> {
        let mut album: Album = self.k.load(album_id)?;
        album.restore()?;
        self.k.commit(&mut album, None)?;
        self.get_album(album_id)?
            .ok_or_else(|| DomainError::not_found("收藏夹不存在"))
    }

    pub fn list_items(
        &self,
        album_id: &str,
        include_deleted: bool,
        limit: Option<i64>,
        offset: i64,
        sort: &str,
    ) -> Res<Vec<Value>> {
        let album = self.get_album(album_id)?;
        match &album {
            Some(a) if include_deleted || !a["deleted"].as_bool().unwrap_or(false) => {}
            _ => return Err(DomainError::not_found("收藏夹不存在")),
        }
        let mut sql = String::from("SELECT * FROM projections_artworks WHERE album_id=?1");
        if !include_deleted {
            sql.push_str(" AND deleted=0");
        }
        sql.push_str(match sort {
            "added_asc" => " ORDER BY added_at ASC, id ASC",
            "manual" => " ORDER BY sort_order ASC, added_at ASC, id ASC",
            _ => " ORDER BY added_at DESC, id DESC",
        });
        let allow_style_profile =
            is_single_artist_album(album.as_ref()) || is_test_set_album(album.as_ref());
        let conn = self.k.store.connect()?;
        let profiles = if allow_style_profile {
            Self::load_profile_map(&conn)?
        } else {
            HashMap::new()
        };
        let mut out = Vec::new();
        if let Some(limit) = limit {
            sql.push_str(" LIMIT ?2 OFFSET ?3");
            let mut stmt = conn.prepare(&sql)?;
            let rows =
                stmt.query_map(params![album_id, limit.max(0), offset.max(0)], artwork_row)?;
            for r in rows {
                let mut item = r?;
                Self::hydrate_item_params(&conn, &mut item);
                Self::attach_style_profile(&mut item, &profiles, allow_style_profile);
                out.push(item);
            }
        } else {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![album_id], artwork_row)?;
            for r in rows {
                let mut item = r?;
                Self::hydrate_item_params(&conn, &mut item);
                Self::attach_style_profile(&mut item, &profiles, allow_style_profile);
                out.push(item);
            }
        }
        if sort == "manual" && limit.is_none() {
            out.sort_by(|a, b| {
                let sa = a["sortOrder"].as_i64().unwrap_or(0);
                let sb = b["sortOrder"].as_i64().unwrap_or(0);
                let group_a = if sa > 0 { 0u8 } else { 1u8 };
                let group_b = if sb > 0 { 0u8 } else { 1u8 };
                group_a
                    .cmp(&group_b)
                    .then_with(|| sa.cmp(&sb))
                    .then_with(|| {
                        natural_name_cmp(
                            a["name"].as_str().unwrap_or(""),
                            b["name"].as_str().unwrap_or(""),
                        )
                    })
                    .then_with(|| {
                        a["addedAt"]
                            .as_i64()
                            .unwrap_or(0)
                            .cmp(&b["addedAt"].as_i64().unwrap_or(0))
                    })
                    .then_with(|| {
                        a["id"]
                            .as_str()
                            .unwrap_or("")
                            .cmp(b["id"].as_str().unwrap_or(""))
                    })
            });
        }
        Ok(out)
    }

    pub fn get_item(&self, item_id: &str, include_deleted: bool) -> Res<Option<Value>> {
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare("SELECT * FROM projections_artworks WHERE id=?1")?;
        let mut rows = stmt.query_map(params![item_id], artwork_row)?;
        match rows.next() {
            Some(r) => {
                let mut item = r?;
                if item["deleted"].as_bool().unwrap_or(false) && !include_deleted {
                    return Ok(None);
                }
                Self::hydrate_item_params(&conn, &mut item);
                let album_id = item["albumId"].as_str().unwrap_or("");
                let album = if album_id.is_empty() {
                    None
                } else {
                    self.get_album(album_id).ok().flatten()
                };
                let allow_style_profile =
                    is_single_artist_album(album.as_ref()) || is_test_set_album(album.as_ref());
                let profiles = if allow_style_profile {
                    Self::load_profile_map(&conn)?
                } else {
                    HashMap::new()
                };
                Self::attach_style_profile(&mut item, &profiles, allow_style_profile);
                Ok(Some(item))
            }
            None => Ok(None),
        }
    }

    /// 按图片 blob 哈希从已完成生图记录 `projections_jobs` 回查完整生成参数（含模型、采样器、种子、提示词与角色槽）。
    fn lookup_job_params(conn: &rusqlite::Connection, blob_hash: &str) -> Option<Map<String, Value>> {
        let clean = blob_hash.trim().to_ascii_lowercase();
        if clean.is_empty() {
            return None;
        }
        let pattern = format!("%{clean}%");
        let (raw_meta, raw_items): (String, String) = conn
            .query_row(
                "SELECT meta_json, items_json FROM projections_jobs
                 WHERE status='done' AND items_json LIKE ?1
                 ORDER BY created_at DESC LIMIT 1",
                [pattern],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        let mut params_obj = match serde_json::from_str::<Value>(&raw_meta).ok()? {
            Value::Object(map) if !map.is_empty() => map,
            _ => return None,
        };
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw_items) {
            if let Some(matched) = items.iter().find(|it| {
                it["blobHash"]
                    .as_str()
                    .map(|s| s.eq_ignore_ascii_case(&clean))
                    .unwrap_or(false)
            }) {
                if matched.get("seed").is_some_and(|v| !v.is_null()) {
                    params_obj.insert("seed".into(), matched["seed"].clone());
                }
                if params_obj.get("width").is_none_or(|v| v.is_null())
                    && matched.get("width").is_some_and(|v| !v.is_null())
                {
                    params_obj.insert("width".into(), matched["width"].clone());
                }
                if params_obj.get("height").is_none_or(|v| v.is_null())
                    && matched.get("height").is_some_and(|v| !v.is_null())
                {
                    params_obj.insert("height".into(), matched["height"].clone());
                }
            }
        }
        if !truthy(params_obj.get("source").unwrap_or(&Value::Null)) {
            params_obj.insert("source".into(), json!("nai-v5"));
        }
        Some(params_obj)
    }

    /// 当已入库的图片缺少 `params`（例如早期由工具归档的 Blob）时，按 `hash` 从生图历史兜底补齐展示参数。
    fn hydrate_item_params(conn: &rusqlite::Connection, item: &mut Value) {
        let has_params = item
            .get("params")
            .and_then(Value::as_object)
            .is_some_and(|m| !m.is_empty());
        if has_params {
            return;
        }
        let hash = item
            .get("hash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(params_obj) = Self::lookup_job_params(conn, &hash) else {
            return;
        };
        let prompt = params_obj
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("");
        let (artists, chain) = extract_artists(prompt);
        let artists_empty = item
            .get("artists")
            .and_then(Value::as_array)
            .is_none_or(|a| a.is_empty());
        if artists_empty && !artists.is_empty() {
            item["artists"] = json!(artists);
        }
        if item
            .get("artistLine")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
            && !chain.is_empty()
        {
            item["artistLine"] = json!(chain);
        }
        item["params"] = Value::Object(params_obj);
    }

    pub fn has_hash(&self, album_id: &str, digest: &str) -> Res<bool> {
        let conn = self.k.store.connect()?;
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM projections_artworks WHERE album_id=?1 AND hash=?2 AND deleted=0",
                params![album_id, digest.to_lowercase()],
                |r| r.get(0),
            )
            .ok();
        Ok(found.is_some())
    }

    pub fn import_bytes(
        &self,
        album_id: &str,
        data: &[u8],
        meta: &Value,
        opts: ImportOptions,
    ) -> Res<Value> {
        let album = self.get_album(album_id)?;
        let album = match album {
            Some(a) if !a["deleted"].as_bool().unwrap_or(false) => a,
            _ => return Err(DomainError::not_found("收藏夹不存在")),
        };
        let empty = json!([]);
        let artists = if get(meta, "artists").is_array() {
            get(meta, "artists")
        } else {
            &empty
        };
        self.assert_single_artist_meta(&album, artists)?;
        let digest = sha256_bytes(data);
        if self.has_hash(album_id, &digest)? {
            return Err(DomainError::conflict("重复"));
        }
        let bucket = Bucket::Favorites(album_id.to_string());
        let (blob_hash, thumb_hash) = self.k.blobs.put_image(&bucket, data, opts.thumb)?;
        if blob_hash != digest {
            return Err(DomainError::internal("哈希写入失败"));
        }
        let size = png_size(data);
        let item_id = match opts.item_id {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => {
                let from_meta = if truthy(get(meta, "id")) {
                    py_str(get(meta, "id"))
                } else {
                    String::new()
                };
                if from_meta.is_empty() {
                    new_id()
                } else {
                    from_meta
                }
            }
        };
        if !valid_id(&item_id) {
            return Err(DomainError::bad("无效的图片 id"));
        }
        let params_v = if get(meta, "params").is_object() {
            get(meta, "params").clone()
        } else {
            json!({})
        };
        let name = if truthy(get(meta, "name")) {
            py_str(get(meta, "name"))
        } else {
            "image".into()
        };
        let added_at = if truthy(get(meta, "addedAt")) {
            to_int(get(meta, "addedAt")).unwrap_or_else(now_ms)
        } else {
            now_ms()
        };
        let width = if has_value(meta, "width") {
            to_int(get(meta, "width"))
                .map(Value::from)
                .ok_or_else(|| DomainError::bad("width 格式错误"))?
        } else {
            size.map(|s| Value::from(s.0)).unwrap_or(Value::Null)
        };
        let height = if has_value(meta, "height") {
            to_int(get(meta, "height"))
                .map(Value::from)
                .ok_or_else(|| DomainError::bad("height 格式错误"))?
        } else {
            size.map(|s| Value::from(s.1)).unwrap_or(Value::Null)
        };
        let artist_strs: Vec<Value> = artists
            .as_array()
            .unwrap()
            .iter()
            .map(|a| Value::String(py_str(a)))
            .collect();
        let mut payload = json!({
            "albumId": album_id,
            "addedAt": added_at,
            "name": take_chars(&name, 240),
            "mime": sniff_mime(data),
            "size": data.len(),
            "blobHash": blob_hash,
            "thumbHash": thumb_hash,
            "width": width,
            "height": height,
            "artists": artist_strs,
            "artistLine": if truthy(get(meta, "artistLine")) { py_str(get(meta, "artistLine")) } else { String::new() },
            "params": params_v,
        });
        if has_value(meta, "sortOrder") {
            if let Some(so) = to_int(get(meta, "sortOrder")) {
                payload["sortOrder"] = json!(so);
            }
        }
        let mut art: Artwork = self.k.load(&item_id)?;
        art.import(payload, opts.command_id)?;
        // 幂等键带上图片 id：同一次请求重试不会重复写入；删除 / 移走后再导入同一张图（新 id）必须能成功。
        let default_cid = format!("artwork.import:{item_id}:{blob_hash}:{album_id}");
        self.k
            .commit(&mut art, Some(opts.command_id.unwrap_or(&default_cid)))?;
        self.get_item(&item_id, false)?
            .ok_or_else(|| DomainError::internal("导入失败"))
    }

    pub fn move_item(&self, item_id: &str, album_id: &str) -> Res<Value> {
        let album = match self.get_album(album_id)? {
            Some(a) if !a["deleted"].as_bool().unwrap_or(false) => a,
            _ => return Err(DomainError::not_found("收藏夹不存在")),
        };
        let item = self
            .get_item(item_id, false)?
            .ok_or_else(|| DomainError::not_found("图片不存在"))?;
        self.assert_single_artist_meta(&album, &item["artists"])?;
        if item["albumId"].as_str() != Some(album_id)
            && self.has_hash(album_id, item["hash"].as_str().unwrap_or(""))?
        {
            return Err(DomainError::conflict("目标收藏夹已有这张图"));
        }
        let old_album = item["albumId"].as_str().unwrap_or("").to_string();
        let hash = item["hash"].as_str().unwrap_or("").to_string();
        let thumb = item["thumbHash"].as_str().unwrap_or("").to_string();
        if old_album != album_id {
            let dest = Bucket::Favorites(album_id.to_string());
            if hash.is_empty() || !self.k.blobs.copy_into(&Slot::image(dest.clone()), &hash)? {
                return Err(DomainError::not_found("图片文件不存在"));
            }
            if !thumb.is_empty() {
                let _ = self.k.blobs.copy_into(&Slot::thumb(dest), &thumb)?;
            }
        }
        let mut art: Artwork = self.k.load(item_id)?;
        art.move_to(album_id)?;
        self.k.commit(&mut art, None)?;
        if old_album != album_id {
            self.strip_gallery_jobs(&old_album, &hash)?;
            let mut files = vec![(hash, Slot::image(Bucket::Favorites(old_album.clone())))];
            if !thumb.is_empty() {
                files.push((thumb, Slot::thumb(Bucket::Favorites(old_album))));
            }
            self.k.release_files(&files)?;
        }
        self.get_item(item_id, false)?
            .ok_or_else(|| DomainError::not_found("图片不存在"))
    }

    pub fn rename_item(&self, item_id: &str, name: &str) -> Res<Value> {
        let mut art: Artwork = self.k.load(item_id)?;
        art.rename(name)?;
        self.k.commit(&mut art, None)?;
        self.get_item(item_id, false)?
            .ok_or_else(|| DomainError::not_found("图片不存在"))
    }

    pub fn reorder_items(&self, album_id: &str, ordered_ids: &[String]) -> Res<Vec<Value>> {
        let _ = self
            .get_album(album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目录不存在"))?;
        for (idx, id) in ordered_ids.iter().enumerate() {
            let Some(item) = self.get_item(id, false)? else {
                continue;
            };
            if item["albumId"].as_str() != Some(album_id) {
                continue;
            }
            let mut art: Artwork = self.k.load(id)?;
            art.set_order((idx as i64 + 1) * 1000)?;
            self.k.commit(&mut art, None)?;
        }
        self.list_items(album_id, false, None, 0, "manual")
    }

    /// 将工作台 Blob 库中已存在的图片（如生图/嵌字/修补成图）直接归档至指定目录。
    pub fn import_existing_blob(
        &self,
        album_id: &str,
        blob_hash: &str,
        name: Option<&str>,
        meta_override: Option<Value>,
    ) -> Res<Value> {
        let clean_hash = blob_hash
            .trim()
            .trim_start_matches("wb://")
            .trim_start_matches("/api/blobs/")
            .trim_start_matches("api/blobs/")
            .to_ascii_lowercase();
        let bytes = self
            .k
            .blobs
            .get(&clean_hash)
            .ok_or_else(|| DomainError::not_found("工作台图片 Blob 不存在"))?;
        let mut meta = meta_override
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        let override_params = meta
            .get("params")
            .and_then(Value::as_object)
            .cloned();
        if let Ok(conn) = self.k.store.connect() {
            if let Some(mut params_obj) = Self::lookup_job_params(&conn, &clean_hash) {
                let prompt = params_obj
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let (artists, chain) = extract_artists(prompt);
                if !meta
                    .get("artists")
                    .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                    && !artists.is_empty()
                {
                    meta["artists"] = json!(artists);
                }
                if !truthy(get(&meta, "artistLine")) && !chain.is_empty() {
                    meta["artistLine"] = json!(chain);
                }
                if !has_value(&meta, "width")
                    && params_obj.get("width").is_some_and(|v| !v.is_null())
                {
                    meta["width"] = params_obj["width"].clone();
                }
                if !has_value(&meta, "height")
                    && params_obj.get("height").is_some_and(|v| !v.is_null())
                {
                    meta["height"] = params_obj["height"].clone();
                }
                if let Some(extra) = override_params {
                    for (k, v) in extra {
                        params_obj.insert(k, v);
                    }
                }
                meta["params"] = Value::Object(params_obj);
            }
        }
        let ext = file_ext(&bytes);
        let final_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.contains('.') {
                    s.to_string()
                } else {
                    format!("{s}.{ext}")
                }
            })
            .unwrap_or_else(|| format!("{}.{ext}", &clean_hash[..clean_hash.len().min(12)]));
        meta["name"] = json!(final_name);
        if self.has_hash(album_id, &clean_hash)? {
            let items = self.list_items(album_id, false, None, 0, "manual")?;
            if let Some(existing) = items
                .into_iter()
                .find(|it| it["hash"].as_str() == Some(clean_hash.as_str()))
            {
                return Ok(existing);
            }
        }
        self.import_bytes(
            album_id,
            &bytes,
            &meta,
            ImportOptions {
                thumb: None,
                command_id: None,
                item_id: None,
            },
        )
    }

    /// 用新的 Blob 原位替换已有图库作品（保留原所属目录、原文件名、原有排序位置及附加元数据）。
    pub fn replace_artwork_with_blob(
        &self,
        artwork_id: &str,
        new_blob_hash: &str,
        meta_override: Option<Value>,
    ) -> Res<Value> {
        let prev = self
            .get_item(artwork_id, false)?
            .ok_or_else(|| DomainError::not_found("待覆盖的原作品不存在"))?;
        let album_id = prev["albumId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DomainError::bad("原作品缺少所属目录"))?
            .to_string();
        let prev_name = prev["name"].as_str().map(str::to_string);
        let prev_order: Vec<String> = self
            .list_items(&album_id, false, None, 0, "manual")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|it| it["id"].as_str().map(str::to_string))
            .collect();

        let mut merged_meta = meta_override
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        if let Some(prev_params) = prev.get("params").and_then(Value::as_object) {
            let mut next_params = prev_params.clone();
            if let Some(new_p) = merged_meta.get("params").and_then(Value::as_object) {
                for (k, v) in new_p {
                    next_params.insert(k.clone(), v.clone());
                }
            }
            merged_meta["params"] = Value::Object(next_params);
        }

        let created = self.import_existing_blob(
            &album_id,
            new_blob_hash,
            prev_name.as_deref(),
            Some(merged_meta),
        )?;
        let new_id = created["id"].as_str().unwrap_or("").to_string();
        if !new_id.is_empty() && new_id != artwork_id {
            let _ = self.delete_item(artwork_id);
            if !prev_order.is_empty() {
                let mut replaced_order: Vec<String> = prev_order
                    .into_iter()
                    .map(|id| if id == artwork_id { new_id.clone() } else { id })
                    .collect();
                if !replaced_order.iter().any(|id| id == &new_id) {
                    replaced_order.push(new_id.clone());
                }
                let _ = self.reorder_items(&album_id, &replaced_order);
            }
        }
        Ok(created)
    }

    // ---------- 项目文本文档 ----------

    pub fn list_docs(&self, album_id: &str) -> Res<Vec<Value>> {
        let _ = self
            .get_album(album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目录不存在"))?;
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare(
            "SELECT * FROM projections_gallery_docs
             WHERE album_id=?1 AND deleted=0
             ORDER BY sort_order ASC, updated_at DESC, id ASC",
        )?;
        let rows = stmt.query_map(params![album_id], doc_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_doc(&self, doc_id: &str) -> Res<Option<Value>> {
        let conn = self.k.store.connect()?;
        let mut stmt = conn.prepare("SELECT * FROM projections_gallery_docs WHERE id=?1")?;
        let mut rows = stmt.query_map(params![doc_id], doc_row)?;
        match rows.next() {
            Some(r) => {
                let d = r?;
                if d["deleted"].as_bool().unwrap_or(false) {
                    Ok(None)
                } else {
                    Ok(Some(d))
                }
            }
            None => Ok(None),
        }
    }

    pub fn create_doc(
        &self,
        album_id: &str,
        name: &str,
        doc_type: &str,
        content: &str,
    ) -> Res<Value> {
        let album = self
            .get_album(album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目录不存在"))?;
        if is_single_artist_album(Some(&album)) || is_test_set_album(Some(&album)) {
            return Err(DomainError::bad("「单画师」与测试集不支持新建文本文档"));
        }
        let doc_id = format!("doc_{}", new_id());
        let now = now_ms();
        let mut doc: GalleryDoc = self.k.load(&doc_id)?;
        doc.create_doc(album_id, name, doc_type, content, now, now)?;
        self.k.commit(&mut doc, None)?;
        self.get_doc(&doc_id)?
            .ok_or_else(|| DomainError::internal("文档创建失败"))
    }

    pub fn update_doc(
        &self,
        doc_id: &str,
        name: Option<&str>,
        doc_type: Option<&str>,
        content: Option<&str>,
    ) -> Res<Value> {
        let mut doc: GalleryDoc = self.k.load(doc_id)?;
        doc.update(name, doc_type, content, now_ms())?;
        self.k.commit(&mut doc, None)?;
        self.get_doc(doc_id)?
            .ok_or_else(|| DomainError::not_found("文档不存在"))
    }

    pub fn move_doc(&self, doc_id: &str, target_album_id: &str) -> Res<Value> {
        let album = self
            .get_album(target_album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目标目录不存在"))?;
        if is_single_artist_album(Some(&album)) || is_test_set_album(Some(&album)) {
            return Err(DomainError::bad("不能将文档移入「单画师」或测试集"));
        }
        let mut doc: GalleryDoc = self.k.load(doc_id)?;
        doc.move_to(target_album_id, now_ms())?;
        self.k.commit(&mut doc, None)?;
        self.get_doc(doc_id)?
            .ok_or_else(|| DomainError::not_found("文档不存在"))
    }

    pub fn delete_doc(&self, doc_id: &str) -> Res<()> {
        let mut doc: GalleryDoc = self.k.load(doc_id)?;
        doc.delete()?;
        self.k.commit(&mut doc, None)?;
        Ok(())
    }

    /// 构建目录树 JSON（含图片数与文档摘要），供前端与 Agent 复用。
    pub fn get_album_tree(&self, root_id: Option<&str>) -> Res<Value> {
        let albums: Vec<Value> = self
            .list_albums(false)?
            .into_iter()
            .filter(|a| !is_test_set_album(Some(a)))
            .collect();
        let build_node = |id: &str, all: &[Value]| -> Res<Value> {
            fn recur(
                svc: &GalleryService,
                id: &str,
                all: &[Value],
                depth: usize,
            ) -> Res<Value> {
                let Some(a) = all.iter().find(|x| x["id"].as_str() == Some(id)) else {
                    return Ok(Value::Null);
                };
                let docs: Vec<Value> = svc
                    .list_docs(id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| {
                        json!({
                            "id": d["id"],
                            "name": d["name"],
                            "docType": d["docType"],
                            "updatedAt": d["updatedAt"],
                        })
                    })
                    .collect();
                let mut children = Vec::new();
                if depth < 16 {
                    for child in all {
                        if child["parentId"].as_str() == Some(id) {
                            if let Some(cid) = child["id"].as_str() {
                                let node = recur(svc, cid, all, depth + 1)?;
                                if !node.is_null() {
                                    children.push(node);
                                }
                            }
                        }
                    }
                }
                Ok(json!({
                    "id": a["id"],
                    "name": a["name"],
                    "parentId": a["parentId"],
                    "kind": a.get("kind").cloned().unwrap_or(Value::Null),
                    "meta": a.get("meta").cloned().unwrap_or_else(|| json!({})),
                    "imageCount": a["count"],
                    "docCount": docs.len(),
                    "docs": docs,
                    "children": children,
                }))
            }
            recur(self, id, all, 0)
        };
        if let Some(rid) = root_id.filter(|s| !s.trim().is_empty()) {
            let node = build_node(rid.trim(), &albums)?;
            if node.is_null() {
                return Err(DomainError::not_found("指定项目或目录不存在"));
            }
            return Ok(node);
        }
        let mut roots = Vec::new();
        for a in &albums {
            if a["parentId"].as_str().unwrap_or("").is_empty() {
                if let Some(id) = a["id"].as_str() {
                    let node = build_node(id, &albums)?;
                    if !node.is_null() {
                        roots.push(node);
                    }
                }
            }
        }
        Ok(json!({ "roots": roots }))
    }

    fn sanitize_export_name(raw: &str, fallback: &str) -> String {
        let cleaned: String = raw
            .trim()
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                    || c.is_control()
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ');
        if trimmed.is_empty() {
            fallback.to_string()
        } else {
            trimmed.to_string()
        }
    }

    fn dedupe_export_name(used: &mut std::collections::HashSet<String>, fname: String) -> String {
        if used.insert(fname.to_lowercase()) {
            return fname;
        }
        let path = std::path::Path::new(&fname);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&fname);
        let ext = path.extension().and_then(|s| s.to_str());
        let mut n = 2usize;
        loop {
            let candidate = match ext {
                Some(e) if !e.is_empty() => format!("{stem}_{n}.{e}"),
                _ => format!("{stem}_{n}"),
            };
            if used.insert(candidate.to_lowercase()) {
                return candidate;
            }
            n += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn export_album_recursive(
        &self,
        aid: &str,
        cur_dir: &std::path::Path,
        all_albums: &[Value],
        recursive: bool,
        number_pages: bool,
        image_count: &mut usize,
        doc_count: &mut usize,
        folder_count: &mut usize,
        depth: usize,
    ) -> Res<()> {
        std::fs::create_dir_all(cur_dir)
            .map_err(|e| DomainError::internal(format!("创建目录失败：{e}")))?;
        let mut used_names = std::collections::HashSet::new();
        let items = self.list_items(aid, false, None, 0, "manual")?;
        let pad = if items.len() >= 100 { 3 } else { 2 };
        for (idx, it) in items.iter().enumerate() {
            let hash = it["hash"].as_str().unwrap_or("");
            let Some(bytes) = self.k.blobs.get(hash) else {
                continue;
            };
            let ext = file_ext(&bytes);
            let raw_name = it["name"].as_str().unwrap_or("page");
            let safe = Self::sanitize_export_name(raw_name, &format!("page_{}", idx + 1));
            let has_ext = std::path::Path::new(&safe)
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| !s.is_empty() && s.len() <= 5)
                .unwrap_or(false);
            let base_with_ext = if has_ext { safe } else { format!("{safe}.{ext}") };
            let fname = if number_pages {
                format!("{:0width$}_{}", idx + 1, base_with_ext, width = pad)
            } else {
                base_with_ext
            };
            let final_name = Self::dedupe_export_name(&mut used_names, fname);
            let dest = cur_dir.join(final_name);
            std::fs::write(&dest, &bytes)
                .map_err(|e| DomainError::internal(format!("写入图片失败：{e}")))?;
            *image_count += 1;
        }
        for doc in self.list_docs(aid).unwrap_or_default() {
            let raw_name = doc["name"].as_str().unwrap_or("note");
            let safe = Self::sanitize_export_name(raw_name, "note");
            let fname = if safe.ends_with(".md") || safe.ends_with(".txt") {
                safe
            } else {
                format!("{safe}.md")
            };
            let final_name = Self::dedupe_export_name(&mut used_names, fname);
            let content = doc["content"].as_str().unwrap_or("");
            std::fs::write(cur_dir.join(final_name), content.as_bytes())
                .map_err(|e| DomainError::internal(format!("写入文档失败：{e}")))?;
            *doc_count += 1;
        }
        if recursive && depth < 16 {
            for child in all_albums {
                if child["parentId"].as_str() == Some(aid) {
                    if let Some(cid) = child["id"].as_str() {
                        let cname = Self::sanitize_export_name(
                            child["name"].as_str().unwrap_or("folder"),
                            "folder",
                        );
                        let final_cname = Self::dedupe_export_name(&mut used_names, cname);
                        *folder_count += 1;
                        self.export_album_recursive(
                            cid,
                            &cur_dir.join(final_cname),
                            all_albums,
                            recursive,
                            number_pages,
                            image_count,
                            doc_count,
                            folder_count,
                            depth + 1,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    /// 将目录（可选递归子目录）中的图片与文本文档按页序批量导出到本地磁盘文件夹。
    pub fn export_folder_to_disk(
        &self,
        album_id: &str,
        dest_root: &std::path::Path,
        recursive: bool,
        number_pages: bool,
    ) -> Res<Value> {
        let root_album = self
            .get_album(album_id)?
            .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
            .ok_or_else(|| DomainError::not_found("目录不存在"))?;

        let all_albums: Vec<Value> = self
            .list_albums(false)?
            .into_iter()
            .filter(|a| !is_test_set_album(Some(a)))
            .collect();

        let root_name = Self::sanitize_export_name(
            root_album["name"].as_str().unwrap_or("export"),
            "export",
        );
        let export_dir = dest_root.join(&root_name);
        std::fs::create_dir_all(&export_dir)
            .map_err(|e| DomainError::internal(format!("创建导出目录失败：{e}")))?;

        let mut image_count = 0usize;
        let mut doc_count = 0usize;
        let mut folder_count = 1usize;

        self.export_album_recursive(
            album_id,
            &export_dir,
            &all_albums,
            recursive,
            number_pages,
            &mut image_count,
            &mut doc_count,
            &mut folder_count,
            0,
        )?;

        Ok(json!({
            "exportDir": export_dir.to_string_lossy(),
            "imageCount": image_count,
            "docCount": doc_count,
            "folderCount": folder_count,
        }))
    }

    /// 将选中的图片、文档与目录批量导出到本地磁盘文件夹（选中几项导出几项）。
    pub fn export_entries_to_disk(
        &self,
        item_ids: &[String],
        doc_ids: &[String],
        album_ids: &[String],
        dest_root: &std::path::Path,
        recursive: bool,
        number_pages: bool,
    ) -> Res<Value> {
        std::fs::create_dir_all(dest_root)
            .map_err(|e| DomainError::internal(format!("创建导出目录失败：{e}")))?;

        let mut used_names = std::collections::HashSet::new();
        let mut seen_items = std::collections::HashSet::new();
        let mut seen_docs = std::collections::HashSet::new();
        let mut seen_albums = std::collections::HashSet::new();

        let mut image_count = 0usize;
        let mut doc_count = 0usize;
        let mut folder_count = 0usize;

        let pad = if item_ids.len() >= 100 { 3 } else { 2 };
        for (idx, id) in item_ids.iter().enumerate() {
            if !seen_items.insert(id.as_str()) {
                continue;
            }
            let Some(it) = self.get_item(id, false)? else {
                continue;
            };
            let hash = it["hash"].as_str().unwrap_or("");
            let Some(bytes) = self.k.blobs.get(hash) else {
                continue;
            };
            let ext = file_ext(&bytes);
            let raw_name = it["name"].as_str().unwrap_or("image");
            let safe = Self::sanitize_export_name(raw_name, &format!("image_{}", idx + 1));
            let has_ext = std::path::Path::new(&safe)
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| !s.is_empty() && s.len() <= 5)
                .unwrap_or(false);
            let base_with_ext = if has_ext { safe } else { format!("{safe}.{ext}") };
            let fname = if number_pages {
                format!("{:0width$}_{}", idx + 1, base_with_ext, width = pad)
            } else {
                base_with_ext
            };
            let final_name = Self::dedupe_export_name(&mut used_names, fname);
            std::fs::write(dest_root.join(final_name), &bytes)
                .map_err(|e| DomainError::internal(format!("写入图片失败：{e}")))?;
            image_count += 1;
        }

        for id in doc_ids {
            if !seen_docs.insert(id.as_str()) {
                continue;
            }
            let Some(doc) = self.get_doc(id)? else {
                continue;
            };
            let raw_name = doc["name"].as_str().unwrap_or("note");
            let safe = Self::sanitize_export_name(raw_name, "note");
            let fname = if safe.ends_with(".md") || safe.ends_with(".txt") {
                safe
            } else {
                format!("{safe}.md")
            };
            let final_name = Self::dedupe_export_name(&mut used_names, fname);
            let content = doc["content"].as_str().unwrap_or("");
            std::fs::write(dest_root.join(final_name), content.as_bytes())
                .map_err(|e| DomainError::internal(format!("写入文档失败：{e}")))?;
            doc_count += 1;
        }

        if !album_ids.is_empty() {
            let all_albums: Vec<Value> = self
                .list_albums(false)?
                .into_iter()
                .filter(|a| !is_test_set_album(Some(a)))
                .collect();
            for aid in album_ids {
                if !seen_albums.insert(aid.as_str()) {
                    continue;
                }
                let Some(album) = self
                    .get_album(aid)?
                    .filter(|a| !a["deleted"].as_bool().unwrap_or(false))
                else {
                    continue;
                };
                let cname = Self::sanitize_export_name(
                    album["name"].as_str().unwrap_or("folder"),
                    "folder",
                );
                let final_cname = Self::dedupe_export_name(&mut used_names, cname);
                folder_count += 1;
                self.export_album_recursive(
                    aid,
                    &dest_root.join(final_cname),
                    &all_albums,
                    recursive,
                    true,
                    &mut image_count,
                    &mut doc_count,
                    &mut folder_count,
                    0,
                )?;
            }
        }

        Ok(json!({
            "exportDir": dest_root.to_string_lossy(),
            "imageCount": image_count,
            "docCount": doc_count,
            "folderCount": folder_count,
        }))
    }

    pub fn delete_item(&self, item_id: &str) -> Res<()> {
        let item = self
            .get_item(item_id, false)?
            .ok_or_else(|| DomainError::not_found("图片不存在"))?;
        let album = item["albumId"].as_str().unwrap_or("").to_string();
        let hash = item["hash"].as_str().unwrap_or("").to_string();
        let mut plan = Purge::default();
        plan.drop_aggregate(item_id);
        {
            let conn = self.k.store.connect()?;
            self.plan_jobs_without(&conn, &album, &hash, &mut plan)?;
        }
        self.k.purge(&plan)?;
        Ok(())
    }

    pub fn clear_album(&self, album_id: &str) -> Res<()> {
        match self.get_album(album_id)? {
            Some(a) if !a["deleted"].as_bool().unwrap_or(false) => {}
            _ => return Err(DomainError::not_found("收藏夹不存在")),
        }
        let mut plan = Purge::default();
        {
            let conn = self.k.store.connect()?;
            for id in self.item_ids(album_id, false)? {
                plan.drop_aggregate(&id);
            }
            for id in self.item_ids(album_id, true)? {
                plan.drop_aggregate(&id);
            }
            self.plan_jobs_for_album(&conn, album_id, &mut plan)?;
        }
        self.k.purge(&plan)?;
        self.k.blobs.prune_dirs();
        Ok(())
    }

    pub fn artwork_at(&self, item_id: &str, version: i64) -> Res<Value> {
        let mut art = Artwork::create(item_id);
        let stream: Vec<_> = self
            .k
            .store
            .load_stream(item_id)?
            .into_iter()
            .filter(|e| e.version <= version)
            .collect();
        if stream.is_empty() {
            return Err(DomainError::not_found("图片不存在"));
        }
        for e in &stream {
            art.apply(e.version, &e.event_type, &e.payload);
        }
        Ok(art.snapshot())
    }

    /// 不带权重的画师池：整个收藏夹里出现过的画师，按 key 去重。
    pub fn pool_for_album(&self, album_id: &str) -> Res<Vec<Value>> {
        let items = self.list_items(album_id, false, None, 0, "added_desc")?;
        let mut seen: Vec<String> = Vec::new();
        let mut pool = Vec::new();
        for item in items {
            if let Some(names) = item["artists"].as_array() {
                for name in names {
                    let s = py_str(name);
                    let key = crate::util::collapse_ws_lower(&s);
                    if key.is_empty() || seen.contains(&key) {
                        continue;
                    }
                    seen.push(key.clone());
                    pool.push(json!({"tag": s, "name": s, "key": key, "weight": 1}));
                }
            }
        }
        Ok(pool)
    }

    fn gallery_jobs(conn: &rusqlite::Connection) -> Res<Vec<(String, Value, Vec<Value>)>> {
        let mut stmt = conn.prepare(
            "SELECT id, client_json, items_json FROM projections_jobs WHERE source='gallery' AND status='done'",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, client, items) = row?;
            let client = client
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null);
            let items = items
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            out.push((id, client, items));
        }
        Ok(out)
    }

    /// 目标收藏夹是 `album`、而且用到这张图的生图任务：拿掉这张，空了就整段清除。
    fn plan_jobs_without(
        &self,
        conn: &rusqlite::Connection,
        album: &str,
        hash: &str,
        plan: &mut Purge,
    ) -> Res<()> {
        let hash = hash.to_lowercase();
        for (id, client, items) in Self::gallery_jobs(conn)? {
            if gallery_target(&client).as_deref() != Some(album) {
                continue;
            }
            let before = items.len();
            let keep: Vec<Value> = items
                .into_iter()
                .filter(|it| py_str(get(it, "blobHash")).trim().to_lowercase() != hash)
                .collect();
            if keep.len() == before {
                continue;
            }
            plan_job_items(conn, &id, &keep, plan)?;
        }
        Ok(())
    }

    fn plan_jobs_for_album(
        &self,
        conn: &rusqlite::Connection,
        album: &str,
        plan: &mut Purge,
    ) -> Res<()> {
        for (id, client, _) in Self::gallery_jobs(conn)? {
            if gallery_target(&client).as_deref() == Some(album) {
                plan.drop_aggregate(&id);
            }
        }
        Ok(())
    }

    fn strip_gallery_jobs(&self, album: &str, hash: &str) -> Res<()> {
        let mut plan = Purge::default();
        {
            let conn = self.k.store.connect()?;
            self.plan_jobs_without(&conn, album, hash, &mut plan)?;
        }
        self.k.purge(&plan)?;
        Ok(())
    }

    fn item_ids(&self, album_id: &str, deleted: bool) -> Res<Vec<String>> {
        let conn = self.k.store.connect()?;
        let mut stmt =
            conn.prepare("SELECT id FROM projections_artworks WHERE album_id=?1 AND deleted=?2")?;
        let rows = stmt.query_map(params![album_id, deleted as i64], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn doc_ids(&self, album_id: &str, deleted: bool) -> Res<Vec<String>> {
        let conn = self.k.store.connect()?;
        let mut stmt = conn
            .prepare("SELECT id FROM projections_gallery_docs WHERE album_id=?1 AND deleted=?2")?;
        let rows = stmt.query_map(params![album_id, deleted as i64], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn assert_single_artist_meta(&self, album: &Value, artists: &Value) -> Res<()> {
        if !is_single_artist_album(Some(album)) && !is_test_set_album(Some(album)) {
            return Ok(());
        }
        if unique_artist_keys(artists).len() != 1 {
            return Err(DomainError::bad(SINGLE_ARTIST_IMPORT_ERROR));
        }
        Ok(())
    }
}

pub fn ensure_default_album(svc: &GalleryService) -> Res<()> {
    if svc
        .list_albums(false)?
        .iter()
        .any(|a| !is_test_set_album(Some(a)))
    {
        return Ok(());
    }
    svc.create_album("默认收藏夹", Some("default"), false, false)?;
    Ok(())
}

pub fn ensure_single_artist_album(svc: &GalleryService) -> Res<()> {
    if let Some(found) = svc.find_single_artist_album(true)? {
        if found["deleted"].as_bool().unwrap_or(false) {
            svc.restore_album(found["id"].as_str().unwrap_or(""))?;
        }
        return Ok(());
    }
    svc.create_album(
        SINGLE_ARTIST_ALBUM_NAME,
        Some(SINGLE_ARTIST_ALBUM_ID),
        true,
        false,
    )?;
    Ok(())
}

#[allow(dead_code)]
pub fn empty_map() -> Map<String, Value> {
    Map::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::gallery::projectors::GalleryProjector;
    use crate::kernel::blobs::BlobStore;
    use crate::kernel::store::EventStore;
    use tempfile::tempdir;

    fn make_service() -> (tempfile::TempDir, GalleryService) {
        let dir = tempdir().unwrap();
        let store = EventStore::open(&dir.path().join("test.db")).unwrap();
        let blobs = BlobStore::open(dir.path()).unwrap();
        let kernel = Kernel::new(store, blobs, vec![Box::new(GalleryProjector)]);
        let svc = GalleryService::new(Arc::new(kernel));
        ensure_default_album(&svc).unwrap();
        ensure_single_artist_album(&svc).unwrap();
        (dir, svc)
    }

    #[test]
    fn comic_project_tree_docs_reorder_and_export() {
        let (dir, svc) = make_service();

        // 1. 创建带模板的漫画项目
        let created = svc
            .create_comic_project("暗夜魔女", "第一卷连载", "rtl", true)
            .unwrap();
        let proj_id = created["album"]["id"].as_str().unwrap().to_string();
        let raw_id = created["folders"]["chapter01Raw"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let script_dir_id = created["folders"]["scripts"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        // 2. 防环检测：不能把漫画项目移入自身子目录
        assert!(svc.move_album(&proj_id, &raw_id, None).is_err());

        // 3. 单画师不可建子目录
        assert!(svc
            .create_album_ex("子目录", SINGLE_ARTIST_ALBUM_ID, "", json!({}), None, false, false)
            .is_err());

        // 4. 文档 CRUD
        let doc = svc
            .create_doc(&script_dir_id, "第01话分镜.md", "storyboard", "# 第一话\n分镜1")
            .unwrap();
        let doc_id = doc["id"].as_str().unwrap().to_string();
        let updated = svc
            .update_doc(&doc_id, None, None, Some("# 第一话\n分镜1-修订"))
            .unwrap();
        assert!(updated["content"].as_str().unwrap().contains("修订"));
        assert_eq!(svc.list_docs(&script_dir_id).unwrap().len(), 1);

        // 5. 导入两张图片并手动重排页序 + 重命名
        let png1 = [0x89, b'P', b'N', b'G', 1, 2, 3, 4];
        let png2 = [0x89, b'P', b'N', b'G', 5, 6, 7, 8];
        let a1 = svc
            .import_bytes(
                &raw_id,
                &png1,
                &json!({"name": "p1.png"}),
                ImportOptions { thumb: None, command_id: None, item_id: None },
            )
            .unwrap();
        let a2 = svc
            .import_bytes(
                &raw_id,
                &png2,
                &json!({"name": "p2.png"}),
                ImportOptions { thumb: None, command_id: None, item_id: None },
            )
            .unwrap();
        let id1 = a1["id"].as_str().unwrap().to_string();
        let id2 = a2["id"].as_str().unwrap().to_string();
        svc.rename_item(&id2, "封面.png").unwrap();
        let reordered = svc
            .reorder_items(&raw_id, &[id2.clone(), id1.clone()])
            .unwrap();
        assert_eq!(reordered[0]["id"].as_str().unwrap(), id2);
        assert_eq!(reordered[0]["name"].as_str().unwrap(), "封面.png");

        // 6. 批量导出到本地目录
        let export_root = dir.path().join("exported");
        let report = svc
            .export_folder_to_disk(&proj_id, &export_root, true, true)
            .unwrap();
        assert_eq!(report["imageCount"].as_u64(), Some(2));
        assert_eq!(report["docCount"].as_u64(), Some(1));
        let raw_dir = export_root.join("暗夜魔女").join("第01话").join("原图");
        assert!(raw_dir.join("01_封面.png").exists());
        assert!(raw_dir.join("02_p1.png").exists());
        assert!(export_root
            .join("暗夜魔女")
            .join("脚本分镜")
            .join("第01话分镜.md")
            .exists());

        // 6.5 按选中条目批量导出（选中几张导出几张）
        let sel_export_one = dir.path().join("exported_sel_one");
        let rep_one = svc
            .export_entries_to_disk(std::slice::from_ref(&id2), &[], &[], &sel_export_one, true, false)
            .unwrap();
        assert_eq!(rep_one["imageCount"].as_u64(), Some(1));
        assert!(sel_export_one.join("封面.png").exists());
        assert!(!sel_export_one.join("p1.png").exists());

        let sel_export_two = dir.path().join("exported_sel_two");
        let rep_two = svc
            .export_entries_to_disk(&[id1.clone(), id2.clone()], std::slice::from_ref(&doc_id), &[], &sel_export_two, true, false)
            .unwrap();
        assert_eq!(rep_two["imageCount"].as_u64(), Some(2));
        assert_eq!(rep_two["docCount"].as_u64(), Some(1));
        assert!(sel_export_two.join("p1.png").exists());
        assert!(sel_export_two.join("封面.png").exists());
        assert!(sel_export_two.join("第01话分镜.md").exists());

        // 7. 递归删除项目，子目录与文档应一并清理
        svc.delete_album(&proj_id).unwrap();
        assert!(svc.get_album(&raw_id).unwrap().is_none());
        assert!(svc.get_doc(&doc_id).unwrap().is_none());
    }

    #[test]
    fn album_within_project_and_active_comic_project_checks() {
        let (_dir, svc) = make_service();

        let p1 = svc
            .create_comic_project("项目A", "简介A", "rtl", true)
            .unwrap();
        let p1_id = p1["album"]["id"].as_str().unwrap().to_string();
        let p1_raw_id = p1["folders"]["chapter01Raw"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let p2 = svc
            .create_comic_project("项目B", "简介B", "ltr", true)
            .unwrap();
        let p2_id = p2["album"]["id"].as_str().unwrap().to_string();
        let p2_raw_id = p2["folders"]["chapter01Raw"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let plain = svc
            .create_album_ex("普通图库", "", "", json!({}), None, false, false)
            .unwrap();
        let plain_id = plain["id"].as_str().unwrap().to_string();

        // get_active_comic_project 仅命中未删除的 comicProject
        assert!(svc.get_active_comic_project(&p1_id).unwrap().is_some());
        assert!(svc.get_active_comic_project(&plain_id).unwrap().is_none());
        assert!(svc.get_active_comic_project("not_exist").unwrap().is_none());

        // is_album_within_project 校验项目根与多层后代
        assert!(svc.is_album_within_project(&p1_id, &p1_id).unwrap());
        assert!(svc.is_album_within_project(&p1_raw_id, &p1_id).unwrap());
        assert_eq!(
            svc.find_owning_comic_project_id(&p1_id).unwrap().as_deref(),
            Some(p1_id.as_str())
        );
        assert_eq!(
            svc.find_owning_comic_project_id(&p1_raw_id).unwrap().as_deref(),
            Some(p1_id.as_str())
        );
        assert_eq!(svc.find_owning_comic_project_id(&plain_id).unwrap(), None);
        assert!(!svc.is_album_within_project(&p2_id, &p1_id).unwrap());
        assert!(!svc.is_album_within_project(&p2_raw_id, &p1_id).unwrap());
        assert!(!svc.is_album_within_project(&plain_id, &p1_id).unwrap());
        assert!(!svc.is_album_within_project("not_exist", &p1_id).unwrap());

        // ensure_album_in_bound_project 公共工具校验
        let ctx_unbound = crate::contexts::agent::ai::agent::core::context::ToolUseContext::builder(
            crate::contexts::agent::ai::agent::types::AgentId::new(),
            std::path::PathBuf::from("."),
        )
        .build()
        .0;
        assert!(crate::contexts::agent::ai::agent::tools::ensure_album_in_bound_project(
            &svc,
            ctx_unbound.as_ref(),
            &p2_raw_id
        )
        .is_ok());

        let ctx_bound = crate::contexts::agent::ai::agent::core::context::ToolUseContext::builder(
            crate::contexts::agent::ai::agent::types::AgentId::new(),
            std::path::PathBuf::from("."),
        )
        .project_id(&p1_id)
        .build()
        .0;
        assert!(crate::contexts::agent::ai::agent::tools::ensure_album_in_bound_project(
            &svc,
            ctx_bound.as_ref(),
            &p1_raw_id
        )
        .is_ok());
        assert!(crate::contexts::agent::ai::agent::tools::ensure_album_in_bound_project(
            &svc,
            ctx_bound.as_ref(),
            &p2_raw_id
        )
        .is_err());
        assert!(crate::contexts::agent::ai::agent::tools::ensure_album_in_bound_project(
            &svc,
            ctx_bound.as_ref(),
            &plain_id
        )
        .is_err());

        // list_project_rule_docs 递归收集本项目下全部 rule 文档，不混入其他项目或非 rule 文档
        let r_root = svc
            .create_doc(&p1_id, "总规则.md", "rule", "全局画风不可变更")
            .unwrap();
        let p1_scripts = p1["folders"]["scripts"]["id"].as_str().unwrap().to_string();
        let r_sub = svc
            .create_doc(&p1_scripts, "台词规则.md", "rule", "禁止书面腔")
            .unwrap();
        let _non_rule = svc
            .create_doc(&p1_scripts, "普通脚本.md", "script", "第一幕")
            .unwrap();
        let _other_proj_rule = svc
            .create_doc(&p2_id, "B项目规则.md", "rule", "其他项目")
            .unwrap();

        let rules = svc.list_project_rule_docs(&p1_id).unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["id"], r_root["id"]);
        assert_eq!(rules[0]["folderPath"].as_str(), Some(""));
        assert_eq!(rules[1]["id"], r_sub["id"]);
        assert_eq!(rules[1]["folderPath"].as_str(), Some("脚本分镜"));
    }
}
