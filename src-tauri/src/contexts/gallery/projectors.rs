use super::rules::resolve_album_kind;
use crate::kernel::bus::Projector;
use crate::kernel::{Res, StoredEvent};
use crate::pyjson::dumps;
use crate::util::{get, or_else, sql, to_int};
use rusqlite::types::Value as S;
use rusqlite::{params_from_iter, Connection, Row};
use serde_json::{json, Value};

pub struct GalleryProjector;

fn t(s: &str) -> S {
    S::Text(s.to_string())
}

fn txt_or_empty(v: &Value) -> S {
    if crate::util::truthy(v) {
        S::Text(crate::util::py_str(v))
    } else {
        S::Text(String::new())
    }
}

impl Projector for GalleryProjector {
    fn handle(&self, event: &StoredEvent, conn: &Connection) -> Res<()> {
        let p = &event.payload;
        let id = &event.aggregate_id;
        let ver = event.version;
        match event.event_type.as_str() {
            "AlbumRegistered" => {
                let empty_obj = json!({});
                let meta_val = if get(p, "meta").is_object() {
                    get(p, "meta")
                } else {
                    &empty_obj
                };
                conn.execute(
                    "INSERT INTO projections_albums (id, name, parent_id, album_kind, meta_json, created_at, sort_order, deleted, version)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)
                     ON CONFLICT(id) DO UPDATE SET
                        name=excluded.name, parent_id=excluded.parent_id,
                        album_kind=excluded.album_kind, meta_json=excluded.meta_json,
                        created_at=excluded.created_at,
                        sort_order=excluded.sort_order, deleted=0, version=excluded.version",
                    params_from_iter([
                        t(id),
                        sql(get(p, "name")),
                        txt_or_empty(get(p, "parentId")),
                        txt_or_empty(get(p, "albumKind")),
                        S::Text(dumps(meta_val)),
                        sql(get(p, "createdAt")),
                        sql(get(p, "order")),
                        S::Integer(ver),
                    ]),
                )?;
            }
            "AlbumRenamed" => {
                conn.execute(
                    "UPDATE projections_albums SET name=?1, version=?2 WHERE id=?3",
                    params_from_iter([sql(get(p, "name")), S::Integer(ver), t(id)]),
                )?;
            }
            "AlbumMoved" => {
                conn.execute(
                    "UPDATE projections_albums SET parent_id=?1, sort_order=COALESCE(?2, sort_order), version=?3 WHERE id=?4",
                    params_from_iter([
                        txt_or_empty(get(p, "parentId")),
                        sql(get(p, "order")),
                        S::Integer(ver),
                        t(id),
                    ]),
                )?;
            }
            "AlbumMetaUpdated" => {
                let empty_obj = json!({});
                let meta_val = if get(p, "meta").is_object() {
                    get(p, "meta")
                } else {
                    &empty_obj
                };
                conn.execute(
                    "UPDATE projections_albums SET album_kind=?1, meta_json=?2, version=?3 WHERE id=?4",
                    params_from_iter([
                        txt_or_empty(get(p, "albumKind")),
                        S::Text(dumps(meta_val)),
                        S::Integer(ver),
                        t(id),
                    ]),
                )?;
            }
            "AlbumDeleted" => {
                conn.execute(
                    "UPDATE projections_albums SET deleted=1, version=?1 WHERE id=?2",
                    params_from_iter([S::Integer(ver), t(id)]),
                )?;
            }
            "AlbumRestored" => {
                conn.execute(
                    "UPDATE projections_albums SET deleted=0, version=?1 WHERE id=?2",
                    params_from_iter([S::Integer(ver), t(id)]),
                )?;
            }
            "ArtworkImported" => {
                let name = or_else(get(p, "name"), &json!("image")).clone();
                let empty_list = json!([]);
                let empty_obj = json!({});
                let added_at = to_int(get(p, "addedAt")).unwrap_or(0);
                let sort_order = to_int(get(p, "sortOrder")).unwrap_or(added_at);
                conn.execute(
                    "INSERT INTO projections_artworks (
                        id, album_id, added_at, sort_order, name, mime, size, hash, thumb_hash,
                        width, height, artists, artist_line, params, deleted, version
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15)
                     ON CONFLICT(id) DO UPDATE SET
                        album_id=excluded.album_id, added_at=excluded.added_at, sort_order=excluded.sort_order,
                        name=excluded.name,
                        mime=excluded.mime, size=excluded.size, hash=excluded.hash,
                        thumb_hash=excluded.thumb_hash, width=excluded.width, height=excluded.height,
                        artists=excluded.artists, artist_line=excluded.artist_line,
                        params=excluded.params, deleted=0, version=excluded.version",
                    params_from_iter([
                        t(id),
                        sql(get(p, "albumId")),
                        S::Integer(added_at),
                        S::Integer(sort_order),
                        sql(&name),
                        sql(get(p, "mime")),
                        sql(get(p, "size")),
                        sql(get(p, "blobHash")),
                        txt_or_empty(get(p, "thumbHash")),
                        sql(get(p, "width")),
                        sql(get(p, "height")),
                        S::Text(dumps(or_else(get(p, "artists"), &empty_list))),
                        txt_or_empty(get(p, "artistLine")),
                        S::Text(dumps(or_else(get(p, "params"), &empty_obj))),
                        S::Integer(ver),
                    ]),
                )?;
            }
            "GalleryViewSelected" => {
                conn.execute(
                    "INSERT INTO projections_gallery_view (id, album_id, test_set_id, preset_id, version)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(id) DO UPDATE SET
                        album_id=excluded.album_id, test_set_id=excluded.test_set_id,
                        preset_id=excluded.preset_id, version=excluded.version",
                    params_from_iter([
                        t(id),
                        txt_or_empty(get(p, "albumId")),
                        txt_or_empty(get(p, "testSetId")),
                        txt_or_empty(get(p, "presetId")),
                        S::Integer(ver),
                    ]),
                )?;
            }
            "ArtistBasketAdded" => {
                if let Some(items) = get(p, "items").as_array() {
                    let added = if crate::util::truthy(get(p, "addedAt")) {
                        sql(get(p, "addedAt"))
                    } else {
                        S::Integer(0)
                    };
                    for item in items {
                        conn.execute(
                            "INSERT OR IGNORE INTO projections_artist_basket (key, name, added_at, sort_order)
                             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM projections_artist_basket))",
                            params_from_iter([sql(get(item, "key")), sql(get(item, "name")), added.clone()]),
                        )?;
                    }
                }
            }
            "ArtistBasketRemoved" => {
                conn.execute(
                    "DELETE FROM projections_artist_basket WHERE key=?1",
                    params_from_iter([txt_or_empty(get(p, "key"))]),
                )?;
            }
            "ArtistBasketCleared" => {
                conn.execute("DELETE FROM projections_artist_basket", [])?;
            }
            "ArtistProfileUpdated" => {
                let empty_list = json!([]);
                let key = if crate::util::truthy(get(p, "key")) {
                    crate::util::py_str(get(p, "key"))
                } else {
                    id.strip_prefix("artist-profile:").unwrap_or(id).to_string()
                };
                let name = if crate::util::truthy(get(p, "name")) {
                    crate::util::py_str(get(p, "name"))
                } else {
                    key.clone()
                };
                let note = get(p, "note").as_str().unwrap_or_default().to_string();
                let source_artwork_id = get(p, "sourceArtworkId")
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let updated_at = to_int(get(p, "updatedAt")).unwrap_or(0);
                conn.execute(
                    "INSERT INTO projections_artist_profiles (
                        key, name, tags_json, note, source_artwork_id, updated_at, version
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(key) DO UPDATE SET
                        name=excluded.name,
                        tags_json=excluded.tags_json,
                        note=excluded.note,
                        source_artwork_id=excluded.source_artwork_id,
                        updated_at=excluded.updated_at,
                        version=excluded.version",
                    params_from_iter([
                        t(&key),
                        t(&name),
                        S::Text(dumps(or_else(get(p, "tags"), &empty_list))),
                        S::Text(note),
                        S::Text(source_artwork_id),
                        S::Integer(updated_at),
                        S::Integer(ver),
                    ]),
                )?;
            }
            "ArtworkMoved" => {
                conn.execute(
                    "UPDATE projections_artworks SET album_id=?1, version=?2 WHERE id=?3",
                    params_from_iter([sql(get(p, "albumId")), S::Integer(ver), t(id)]),
                )?;
            }
            "ArtworkRenamed" => {
                conn.execute(
                    "UPDATE projections_artworks SET name=?1, version=?2 WHERE id=?3",
                    params_from_iter([sql(get(p, "name")), S::Integer(ver), t(id)]),
                )?;
            }
            "ArtworkReordered" => {
                conn.execute(
                    "UPDATE projections_artworks SET sort_order=?1, version=?2 WHERE id=?3",
                    params_from_iter([sql(get(p, "sortOrder")), S::Integer(ver), t(id)]),
                )?;
            }
            "ArtworkDeleted" => {
                conn.execute(
                    "UPDATE projections_artworks SET deleted=1, version=?1 WHERE id=?2",
                    params_from_iter([S::Integer(ver), t(id)]),
                )?;
            }
            "ArtworkRestored" => {
                conn.execute(
                    "UPDATE projections_artworks SET deleted=0, version=?1 WHERE id=?2",
                    params_from_iter([S::Integer(ver), t(id)]),
                )?;
            }
            "GalleryDocCreated" => {
                let now = to_int(get(p, "createdAt")).unwrap_or(0);
                let updated = to_int(get(p, "updatedAt")).unwrap_or(now);
                let sort_order = to_int(get(p, "sortOrder")).unwrap_or(now);
                let content = get(p, "content").as_str().unwrap_or_default().to_string();
                conn.execute(
                    "INSERT INTO projections_gallery_docs (
                        id, album_id, name, doc_type, content, sort_order,
                        created_at, updated_at, deleted, version
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)
                     ON CONFLICT(id) DO UPDATE SET
                        album_id=excluded.album_id, name=excluded.name, doc_type=excluded.doc_type,
                        content=excluded.content, sort_order=excluded.sort_order,
                        created_at=excluded.created_at, updated_at=excluded.updated_at,
                        deleted=0, version=excluded.version",
                    params_from_iter([
                        t(id),
                        sql(get(p, "albumId")),
                        sql(get(p, "name")),
                        txt_or_empty(get(p, "docType")),
                        S::Text(content),
                        S::Integer(sort_order),
                        S::Integer(now),
                        S::Integer(updated),
                        S::Integer(ver),
                    ]),
                )?;
            }
            "GalleryDocUpdated" => {
                let content = get(p, "content").as_str().unwrap_or_default().to_string();
                conn.execute(
                    "UPDATE projections_gallery_docs
                     SET name=?1, doc_type=?2, content=?3, updated_at=?4, version=?5
                     WHERE id=?6",
                    params_from_iter([
                        sql(get(p, "name")),
                        txt_or_empty(get(p, "docType")),
                        S::Text(content),
                        sql(get(p, "updatedAt")),
                        S::Integer(ver),
                        t(id),
                    ]),
                )?;
            }
            "GalleryDocMoved" => {
                conn.execute(
                    "UPDATE projections_gallery_docs SET album_id=?1, updated_at=?2, version=?3 WHERE id=?4",
                    params_from_iter([
                        sql(get(p, "albumId")),
                        sql(get(p, "updatedAt")),
                        S::Integer(ver),
                        t(id),
                    ]),
                )?;
            }
            "GalleryDocDeleted" => {
                conn.execute(
                    "UPDATE projections_gallery_docs SET deleted=1, version=?1 WHERE id=?2",
                    params_from_iter([S::Integer(ver), t(id)]),
                )?;
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn album_row(row: &Row, count: Option<i64>) -> rusqlite::Result<Value> {
    let id: String = row.get("id")?;
    let name: String = row.get("name")?;
    let parent_id: String = row
        .get::<_, Option<String>>("parent_id")
        .unwrap_or(None)
        .unwrap_or_default();
    let stored_kind: String = row
        .get::<_, Option<String>>("album_kind")
        .unwrap_or(None)
        .unwrap_or_default();
    let meta = parse_json_col(
        row.get::<_, Option<String>>("meta_json").unwrap_or(None),
        "{}",
    );
    let mut out = json!({
        "id": id,
        "name": name,
        "parentId": parent_id,
        "meta": meta,
        "createdAt": row.get::<_, i64>("created_at")?,
        "order": row.get::<_, i64>("sort_order")?,
        "deleted": row.get::<_, i64>("deleted")? != 0,
        "version": row.get::<_, i64>("version")?,
    });
    if let Some(kind) = resolve_album_kind(&id, &name, &stored_kind) {
        out["kind"] = json!(kind);
    }
    if let Some(c) = count {
        out["count"] = json!(c);
    }
    if let Ok(dc) = row.get::<_, i64>("doc_count") {
        out["docCount"] = json!(dc);
    }
    if let Ok(cc) = row.get::<_, i64>("child_count") {
        out["childCount"] = json!(cc);
    }
    Ok(out)
}

fn parse_json_col(raw: Option<String>, fallback: &str) -> Value {
    let text = raw
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string());
    serde_json::from_str(&text).unwrap_or_else(|_| serde_json::from_str(fallback).unwrap())
}

pub fn doc_row(row: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, String>("id")?,
        "albumId": row.get::<_, String>("album_id")?,
        "name": row.get::<_, String>("name")?,
        "docType": row.get::<_, Option<String>>("doc_type")?.unwrap_or_else(|| "note".into()),
        "content": row.get::<_, Option<String>>("content")?.unwrap_or_default(),
        "sortOrder": row.get::<_, i64>("sort_order")?,
        "createdAt": row.get::<_, i64>("created_at")?,
        "updatedAt": row.get::<_, i64>("updated_at")?,
        "deleted": row.get::<_, i64>("deleted")? != 0,
        "version": row.get::<_, i64>("version")?,
    }))
}

pub fn artist_profile_row(row: &Row) -> rusqlite::Result<Value> {
    let tags = parse_json_col(row.get::<_, Option<String>>("tags_json")?, "[]");
    Ok(json!({
        "key": row.get::<_, String>("key")?,
        "name": row.get::<_, String>("name")?,
        "tags": tags,
        "note": row.get::<_, Option<String>>("note")?.unwrap_or_default(),
        "sourceArtworkId": row.get::<_, Option<String>>("source_artwork_id")?.unwrap_or_default(),
        "updatedAt": row.get::<_, i64>("updated_at")?,
        "version": row.get::<_, i64>("version")?,
    }))
}

pub fn artwork_row(row: &Row) -> rusqlite::Result<Value> {
    let thumb: String = row
        .get::<_, Option<String>>("thumb_hash")?
        .unwrap_or_default();
    let digest: String = row.get("hash")?;
    let artists = parse_json_col(row.get("artists")?, "[]");
    let params = parse_json_col(row.get("params")?, "{}");
    let thumb_src = if thumb.is_empty() {
        digest.clone()
    } else {
        thumb.clone()
    };
    let added_at: i64 = row.get("added_at")?;
    let sort_order: i64 = row
        .get::<_, Option<i64>>("sort_order")
        .unwrap_or(None)
        .unwrap_or(added_at);
    Ok(json!({
        "id": row.get::<_, String>("id")?,
        "albumId": row.get::<_, String>("album_id")?,
        "addedAt": added_at,
        "sortOrder": sort_order,
        "name": row.get::<_, String>("name")?,
        "mime": row.get::<_, Option<String>>("mime")?,
        "size": row.get::<_, Option<i64>>("size")?,
        "hash": digest,
        "thumbHash": thumb,
        "width": row.get::<_, Option<i64>>("width")?,
        "height": row.get::<_, Option<i64>>("height")?,
        "artists": artists,
        "artistLine": row.get::<_, Option<String>>("artist_line")?.unwrap_or_default(),
        "params": params,
        "deleted": row.get::<_, i64>("deleted")? != 0,
        "version": row.get::<_, i64>("version")?,
        "imageUrl": format!("/api/blobs/{digest}"),
        "thumbUrl": format!("/api/blobs/{thumb_src}"),
    }))
}
