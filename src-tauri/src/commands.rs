//! Tauri 命令：和 Python 版 FastAPI 的路由一一对应，返回值形状保持不变（`{albums: [...]}` 之类），
//! 错误统一序列化成 `{error, status}`，前端 `src/api/client.ts` 会把它还原成 `ApiError`。
//!
//! 返回给前端的 JSON 一律过一遍 `to_client`，把库里保存的旧式 `/api/blobs/...` 地址换成 `wb://` 协议地址。

use crate::app::Services;
use crate::contexts::agent::project_sync::ProjectSyncChange;
use crate::contexts::gallery::application::ImportOptions;
use crate::contexts::generation::nai_payload::uc_presets_json;
use crate::kernel::bus::verify_chain;
use crate::kernel::integrity::{backup_hint, rebuild_projections, verify_all};
use crate::kernel::transfer::{export_db, export_pack, import_db};
use crate::kernel::{DomainError, Res};
use crate::util::{get, py_str, to_client, truthy};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::ipc::{InvokeBody, Request};
use tauri::State;
use tauri::{Emitter, Manager};

type S<'a> = State<'a, Arc<Services>>;
type R = Result<Value, DomainError>;

fn out(v: Value) -> R {
    Ok(to_client(v))
}

fn is_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn raw_body<'a>(req: &'a Request<'_>) -> Res<&'a [u8]> {
    match req.body() {
        InvokeBody::Raw(bytes) => Ok(bytes.as_slice()),
        _ => Err(DomainError::bad("请求格式错误")),
    }
}

fn text_of(v: &Value) -> String {
    if truthy(v) {
        py_str(v)
    } else {
        String::new()
    }
}

// ---------- 健康检查 / 完整性 ----------

#[tauri::command]
pub fn health() -> Value {
    json!({"ok": true})
}

#[tauri::command]
pub fn open_devtools(window: tauri::WebviewWindow) {
    window.open_devtools();
}

#[tauri::command]
pub fn logs_snapshot(s: S<'_>) -> Value {
    json!({"records": s.logger.snapshot()})
}

#[tauri::command]
pub fn logs_clear(s: S<'_>) -> Value {
    s.logger.clear();
    json!({"ok": true})
}

fn sanitize_download_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() {
        "download.png".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 原生写入系统「下载」目录（自动重名编号），避免 WebView2 连续 `<a download>` 触发浏览器多文件下载权限弹窗并被静默拦截。
#[tauri::command(async)]
pub fn save_download_file(app: tauri::AppHandle, filename: String, bytes: Vec<u8>) -> R {
    use tauri::Manager;
    let dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().desktop_dir())
        .or_else(|_| app.path().home_dir())
        .map_err(|e| DomainError::internal(format!("无法定位系统下载目录：{e}")))?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| DomainError::internal(format!("无法创建下载目录：{e}")))?;

    let safe_name = sanitize_download_filename(&filename);
    let mut dest = dir.join(&safe_name);
    if dest.exists() {
        let path_obj = std::path::Path::new(&safe_name);
        let stem = path_obj
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("download");
        let ext = path_obj
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        for idx in 1..=9999u32 {
            let candidate = if ext.is_empty() {
                format!("{stem} ({idx})")
            } else {
                format!("{stem} ({idx}).{ext}")
            };
            let p = dir.join(&candidate);
            if !p.exists() {
                dest = p;
                break;
            }
        }
    }
    std::fs::write(&dest, &bytes)
        .map_err(|e| DomainError::internal(format!("写入下载文件失败：{e}")))?;
    let final_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&safe_name)
        .to_string();
    Ok(json!({
        "ok": true,
        "path": dest.to_string_lossy(),
        "filename": final_name,
    }))
}

#[tauri::command]
pub async fn integrity_verify(s: S<'_>) -> R {
    let svc = s.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        verify_all(&svc.kernel.store, &svc.kernel.blobs, &svc.kernel.projectors)
    })
    .await
    .map_err(|e| DomainError::internal(format!("任务异常：{e}")))?
}

#[tauri::command]
pub async fn integrity_rebuild(s: S<'_>) -> R {
    let svc = s.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> R {
        let count = rebuild_projections(&svc.kernel.store, &svc.kernel.projectors)?;
        let chain = verify_chain(&svc.kernel.store)?;
        Ok(json!({"rebuilt": count, "chain": chain}))
    })
    .await
    .map_err(|e| DomainError::internal(format!("任务异常：{e}")))?
}

#[tauri::command]
pub fn integrity_backup(s: S<'_>) -> R {
    Ok(backup_hint(&s.data_dir))
}

fn jobs_busy_error() -> DomainError {
    DomainError::conflict("还有生图任务在排队或进行中，请等它们结束或取消后再导入")
}

/// 导出/导入大文件时把进度推给前端：`transfer-progress` 事件，`{phase, done, total}`。
fn progress_emitter(app: &tauri::AppHandle) -> impl Fn(&str, u64, u64) + '_ {
    move |phase: &str, done: u64, total: u64| {
        let _ = app.emit(
            "transfer-progress",
            json!({"phase": phase, "done": done, "total": total}),
        );
    }
}

fn save_dialog(
    app: &tauri::AppHandle,
    title: &str,
    name: String,
    filter: (&str, &[&str]),
) -> Option<tauri_plugin_dialog::FilePath> {
    use tauri_plugin_dialog::DialogExt;
    let mut dialog = app
        .dialog()
        .file()
        .set_title(title)
        .set_file_name(name)
        .add_filter(filter.0, filter.1);
    if let Some(win) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&win);
    }
    dialog.blocking_save_file()
}

fn picked_path(p: tauri_plugin_dialog::FilePath) -> Res<std::path::PathBuf> {
    p.into_path()
        .map_err(|e| DomainError::bad(format!("无法使用所选路径：{e}")))
}

/// 弹出系统「另存为」对话框，把事件库导出成单个 SQLite 文件（不含图片）。用户取消返回 `{cancelled: true}`。
#[tauri::command]
pub async fn db_export(app: tauri::AppHandle, s: S<'_>, suggested_name: Option<String>) -> R {
    let svc = s.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> R {
        let name = suggested_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "workbench-events.sqlite".to_string());
        let Some(picked) = save_dialog(
            &app,
            "导出数据库",
            name,
            ("SQLite 数据库", &["sqlite", "db"]),
        ) else {
            return Ok(json!({"cancelled": true}));
        };
        let mut info = export_db(&svc.kernel.store, &picked_path(picked)?)?;
        info["cancelled"] = json!(false);
        Ok(info)
    })
    .await
    .map_err(|e| DomainError::internal(format!("任务异常：{e}")))?
}

/// 弹出系统「另存为」对话框，把数据库和图片打成一个 zip 完整包。进度走 `transfer-progress` 事件。
#[tauri::command]
pub async fn db_export_pack(app: tauri::AppHandle, s: S<'_>, suggested_name: Option<String>) -> R {
    let svc = s.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> R {
        let name = suggested_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "workbench-pack.zip".to_string());
        let Some(picked) = save_dialog(&app, "导出数据库和图片", name, ("完整包 (zip)", &["zip"]))
        else {
            return Ok(json!({"cancelled": true}));
        };
        let emit = progress_emitter(&app);
        let mut info = export_pack(
            &svc.kernel.store,
            &svc.kernel.blobs,
            &svc.data_dir,
            &picked_path(picked)?,
            &emit,
        )?;
        info["cancelled"] = json!(false);
        Ok(info)
    })
    .await
    .map_err(|e| DomainError::internal(format!("任务异常：{e}")))?
}

/// 弹出系统「打开文件」对话框，选一个数据库或完整包替换当前数据（先自动备份），再重建投影。
#[tauri::command]
pub async fn db_import(app: tauri::AppHandle, s: S<'_>) -> R {
    use tauri_plugin_dialog::DialogExt;
    let svc = s.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> R {
        if svc.generation.has_active_jobs()? {
            return Err(jobs_busy_error());
        }
        let mut dialog = app
            .dialog()
            .file()
            .set_title("导入数据库")
            .add_filter("数据库或完整包", &["sqlite", "db", "sqlite3", "zip"])
            .add_filter("所有文件", &["*"]);
        if let Some(win) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&win);
        }
        let Some(picked) = dialog.blocking_pick_file() else {
            return Ok(json!({"cancelled": true}));
        };
        let path = picked_path(picked)?;
        // 再查一次：对话框开着的时候可能已经有人提交了任务。
        if svc.generation.has_active_jobs()? {
            return Err(jobs_busy_error());
        }
        let emit = progress_emitter(&app);
        let mut info = import_db(
            &svc.kernel.store,
            &svc.kernel.blobs,
            &svc.kernel.projectors,
            &svc.data_dir,
            &path,
            &emit,
        )?;
        svc.settings.reload()?;
        svc.logger
            .set_enabled(svc.settings.value_bool("system", "debugMode", false));
        svc.generation.invalidate_status();
        crate::app::ensure_defaults(&svc)?;
        info["cancelled"] = json!(false);
        Ok(info)
    })
    .await
    .map_err(|e| DomainError::internal(format!("任务异常：{e}")))?
}

// ---------- 设置 ----------

#[tauri::command(async)]
pub fn settings_get(s: S<'_>) -> R {
    Ok(s.settings.public())
}

#[tauri::command(async)]
pub fn settings_put(s: S<'_>, patch: Value) -> R {
    let res = s.settings.update(&patch)?;
    let debug = s.settings.value_bool("system", "debugMode", false);
    s.logger.set_enabled(debug);
    if patch.get("network").is_some() {
        s.agent.sync_network_proxy();
    }
    if patch.get("generation").is_some() {
        let min_sec = s.settings.value_i64("generation", "queueDelayMinSec", 8);
        let max_sec = s.settings.value_i64("generation", "queueDelayMaxSec", 30);
        let concurrency = s.settings.value_i64("generation", "concurrency", 1);
        s.logger.scoped("settings").debug(
            "settings.generation",
            json!({
                "patch": patch.get("generation"),
                "effective": {
                    "queueDelayMinSec": min_sec,
                    "queueDelayMaxSec": max_sec,
                    "concurrency": concurrency,
                }
            }),
        );
    }
    Ok(res)
}

#[tauri::command(async)]
pub fn settings_reset(s: S<'_>, section: Option<String>) -> R {
    let res = s
        .settings
        .reset(section.as_deref().filter(|x| !x.is_empty()))?;
    s.logger
        .set_enabled(s.settings.value_bool("system", "debugMode", false));
    Ok(res)
}

#[tauri::command(async)]
pub fn settings_import(s: S<'_>, settings: Value) -> R {
    let res = s.settings.replace(&settings)?;
    s.logger
        .set_enabled(s.settings.value_bool("system", "debugMode", false));
    Ok(res)
}

#[tauri::command(async)]
pub fn settings_system(s: S<'_>) -> R {
    let mut info = s.settings.system_info(&s.data_dir, &s.kernel.blobs)?;
    info["port"] = Value::Null;
    info["version"] = json!(env!("CARGO_PKG_VERSION"));
    Ok(info)
}

#[tauri::command(async)]
pub fn storage_status(s: S<'_>) -> R {
    out(crate::contexts::storage::status(&s.kernel)?)
}

#[tauri::command(async)]
pub fn storage_plan(s: S<'_>) -> R {
    let svc = s.inner().clone();
    out(crate::contexts::storage::plan(&svc.kernel, &svc.data_dir)?)
}

#[tauri::command(async)]
pub fn storage_migrate(s: S<'_>) -> R {
    let svc = s.inner().clone();
    out(crate::contexts::storage::migrate(
        &svc.kernel,
        &svc.data_dir,
    )?)
}

#[tauri::command(async)]
pub fn db_vacuum(s: S<'_>) -> R {
    out(crate::contexts::storage::vacuum(&s.kernel.store)?)
}

// ---------- 图库 ----------

#[tauri::command(async)]
pub fn gallery_list_albums(s: S<'_>) -> R {
    out(json!({"albums": s.gallery.list_albums(false)?}))
}

#[tauri::command(async)]
pub fn gallery_create_album(
    s: S<'_>,
    name: Option<String>,
    id: Option<String>,
    parent_id: Option<String>,
    kind: Option<String>,
    meta: Option<Value>,
    with_template: Option<bool>,
) -> R {
    let raw_kind = kind.as_deref().unwrap_or("").trim();
    if raw_kind == crate::contexts::gallery::rules::COMIC_PROJECT_KIND
        && parent_id.as_deref().unwrap_or("").trim().is_empty()
    {
        let meta_obj = meta.unwrap_or_else(|| json!({}));
        let desc = meta_obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let dir = meta_obj
            .get("readingDirection")
            .and_then(Value::as_str)
            .unwrap_or("rtl");
        let res = s.gallery.create_comic_project(
            name.as_deref().unwrap_or(""),
            desc,
            dir,
            with_template.unwrap_or(true),
        )?;
        let pid = res["album"]["id"].as_str().unwrap_or("").to_string();
        s.agent.project_sync.record_user_change(ProjectSyncChange {
            kind: "album",
            op: "create",
            project_id: (!pid.is_empty()).then_some(pid.clone()),
            album_id: (!pid.is_empty()).then_some(pid),
            album_kind: Some("comicProject".into()),
            summary: format!("新建漫画项目「{}」", name.as_deref().unwrap_or("")),
            ..Default::default()
        });
        return out(res);
    }
    let album = s.gallery.create_album_ex(
        name.as_deref().unwrap_or(""),
        parent_id.as_deref().unwrap_or(""),
        raw_kind,
        meta.unwrap_or_else(|| json!({})),
        id.as_deref().filter(|x| !x.is_empty()),
        false,
        false,
    )?;
    let aid = album["id"].as_str().unwrap_or("").to_string();
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "album",
        op: "create",
        album_id: (!aid.is_empty()).then_some(aid),
        album_kind: album["kind"].as_str().map(str::to_string),
        summary: format!("新建目录「{}」", album["name"].as_str().unwrap_or("")),
        ..Default::default()
    });
    out(json!({"album": album}))
}

#[tauri::command(async)]
pub fn gallery_move_album(
    s: S<'_>,
    id: String,
    parent_id: Option<String>,
    order: Option<i64>,
) -> R {
    let album = s
        .gallery
        .move_album(&id, parent_id.as_deref().unwrap_or(""), order)?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "album",
        op: "move",
        album_id: Some(id),
        summary: format!("移动目录「{}」", album["name"].as_str().unwrap_or("")),
        ..Default::default()
    });
    out(json!({"album": album}))
}

#[tauri::command(async)]
pub fn gallery_update_album_meta(
    s: S<'_>,
    id: String,
    kind: Option<String>,
    meta: Option<Value>,
) -> R {
    let prev_project = s
        .gallery
        .find_owning_comic_project_id(&id)
        .ok()
        .flatten();
    let album = s
        .gallery
        .update_album_meta(&id, kind.as_deref(), meta)?;
    let new_kind = album["kind"].as_str().unwrap_or("").to_string();
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "album",
        op: "meta",
        project_id: prev_project.or_else(|| {
            if new_kind == crate::contexts::gallery::rules::COMIC_PROJECT_KIND {
                Some(id.clone())
            } else {
                None
            }
        }),
        album_id: Some(id),
        album_kind: Some(new_kind),
        summary: format!("更新项目属性「{}」", album["name"].as_str().unwrap_or("")),
        ..Default::default()
    });
    out(json!({"album": album}))
}

#[tauri::command(async)]
pub fn gallery_get_tree(s: S<'_>, root_id: Option<String>) -> R {
    out(s.gallery.get_album_tree(root_id.as_deref())?)
}

#[tauri::command(async)]
pub fn gallery_get_view(s: S<'_>) -> R {
    out(json!({"view": s.gallery.view()?}))
}

#[tauri::command(async)]
pub fn gallery_put_view(s: S<'_>, view: Value) -> R {
    if !view.is_object() {
        return Err(DomainError::bad("参数格式错误"));
    }
    out(json!({"view": s.gallery.select_view(&view)?}))
}

#[tauri::command(async)]
pub fn gallery_get_basket(s: S<'_>) -> R {
    out(json!({"artists": s.gallery.basket()?}))
}

#[tauri::command(async)]
pub fn gallery_add_basket(s: S<'_>, names: Option<Value>) -> R {
    let names = names.unwrap_or_else(|| json!([]));
    out(json!({"artists": s.gallery.basket_add(&names)?}))
}

#[tauri::command(async)]
pub fn gallery_remove_basket(s: S<'_>, key: String) -> R {
    out(json!({"artists": s.gallery.basket_remove(&key)?}))
}

#[tauri::command(async)]
pub fn gallery_clear_basket(s: S<'_>) -> R {
    out(json!({"artists": s.gallery.basket_clear()?}))
}

#[tauri::command(async)]
pub fn gallery_list_artist_profiles(s: S<'_>) -> R {
    out(json!({"profiles": s.gallery.list_artist_profiles()?}))
}

#[tauri::command(async)]
pub fn gallery_set_artist_profile(
    s: S<'_>,
    name: String,
    tags: Vec<String>,
    note: Option<String>,
    source_artwork_id: Option<String>,
) -> R {
    let profile = s.gallery.set_artist_profile(
        &name,
        tags,
        note.as_deref().unwrap_or(""),
        source_artwork_id.as_deref().unwrap_or(""),
    )?;
    out(json!({"profile": profile}))
}

#[tauri::command(async)]
pub fn artist_tagger_start(
    s: S<'_>,
    mode: Option<String>,
    artists: Option<Vec<String>>,
    concurrency: Option<usize>,
    custom_instruction: Option<String>,
    session_id: Option<String>,
) -> R {
    let req = crate::contexts::agent::artist_tagger::StartTaggingRequest {
        mode,
        artists: artists.unwrap_or_default(),
        concurrency,
        custom_instruction,
        session_id,
    };
    let status = s
        .agent
        .artist_tagger
        .start(req)
        .map_err(|e| crate::kernel::DomainError::bad(e.to_string()))?;
    out(json!({"status": status}))
}

#[tauri::command(async)]
pub fn artist_tagger_status(s: S<'_>) -> R {
    out(json!({"status": s.agent.artist_tagger.status()}))
}

#[tauri::command(async)]
pub fn artist_tagger_cancel(s: S<'_>) -> R {
    out(json!({"status": s.agent.artist_tagger.cancel()}))
}

#[tauri::command(async)]
pub fn gallery_create_test_set(s: S<'_>, name: Option<String>) -> R {
    out(json!({"album": s.gallery.create_test_set(name.as_deref().unwrap_or(""))?}))
}

#[tauri::command(async)]
pub fn gallery_rename_album(s: S<'_>, id: String, name: Option<String>) -> R {
    let album = s.gallery.rename_album(&id, name.as_deref().unwrap_or(""))?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "album",
        op: "rename",
        album_id: Some(id),
        summary: format!("重命名目录为「{}」", album["name"].as_str().unwrap_or("")),
        ..Default::default()
    });
    out(json!({"album": album}))
}

#[tauri::command(async)]
pub fn gallery_delete_album(s: S<'_>, id: String) -> R {
    let prev = s.gallery.get_album(&id).ok().flatten();
    let prev_project = s.gallery.find_owning_comic_project_id(&id).ok().flatten();
    s.gallery.delete_album(&id)?;
    let label = prev
        .as_ref()
        .and_then(|a| a["name"].as_str())
        .unwrap_or(&id)
        .to_string();
    let kind_str = prev
        .as_ref()
        .and_then(|a| a["kind"].as_str())
        .map(str::to_string);
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "album",
        op: "delete",
        project_id: prev_project,
        album_id: Some(id),
        album_kind: kind_str,
        summary: format!("删除目录「{label}」"),
        ..Default::default()
    });
    Ok(Value::Null)
}

#[tauri::command(async)]
pub fn gallery_list_items(
    s: S<'_>,
    album_id: String,
    limit: Option<i64>,
    offset: Option<i64>,
    sort: Option<String>,
) -> R {
    let items = s.gallery.list_items(
        &album_id,
        false,
        limit,
        offset.unwrap_or(0),
        sort.as_deref().unwrap_or("added_desc"),
    )?;
    out(json!({"items": items}))
}

#[tauri::command(async)]
pub fn gallery_clear_album(s: S<'_>, album_id: String) -> R {
    s.gallery.clear_album(&album_id)?;
    Ok(Value::Null)
}

#[tauri::command(async)]
pub fn gallery_has_hash(s: S<'_>, album_id: String, hash: String) -> R {
    let digest = hash.trim().to_lowercase();
    if !is_hash(&digest) {
        return Err(DomainError::bad("无效的哈希"));
    }
    Ok(json!({"exists": s.gallery.has_hash(&album_id, &digest)?}))
}

/// 导入图片：请求体是自定义二进制帧（见前端 `api/gallery.ts` 的 `packImport`）：
/// `u32le 头长度 | 头 JSON {albumId, meta, thumbLen} | 缩略图字节 | 原图字节`。
#[tauri::command(async)]
pub fn gallery_import_item(s: S<'_>, request: Request<'_>) -> R {
    let body = raw_body(&request)?;
    if body.len() < 4 {
        return Err(DomainError::bad("缺少图片文件"));
    }
    let head_len = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    if body.len() < 4 + head_len {
        return Err(DomainError::bad("请求格式错误"));
    }
    let head: Value = serde_json::from_slice(&body[4..4 + head_len])
        .map_err(|_| DomainError::bad("请求格式错误"))?;
    let rest = &body[4 + head_len..];
    let thumb_len = head["thumbLen"].as_u64().unwrap_or(0) as usize;
    if rest.len() < thumb_len {
        return Err(DomainError::bad("请求格式错误"));
    }
    let (thumb, file) = rest.split_at(thumb_len);
    if file.is_empty() {
        return Err(DomainError::bad("缺少图片文件"));
    }
    let meta = head.get("meta").cloned().unwrap_or_else(|| json!({}));
    if !meta.is_object() {
        return Err(DomainError::bad("元数据格式错误"));
    }
    let album_id = text_of(get(&head, "albumId"));
    let item = s.gallery.import_bytes(
        &album_id,
        file,
        &meta,
        ImportOptions {
            thumb: if thumb.is_empty() { None } else { Some(thumb) },
            command_id: None,
            item_id: None,
        },
    )?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "artwork",
        op: "create",
        album_id: item["albumId"].as_str().map(str::to_string),
        artwork_id: item["id"].as_str().map(str::to_string),
        summary: format!("导入图片「{}」", item["name"].as_str().unwrap_or("图片")),
        ..Default::default()
    });
    out(json!({"item": item}))
}

#[tauri::command(async)]
pub fn gallery_move_item(s: S<'_>, id: String, album_id: Option<String>) -> R {
    let target = album_id.as_deref().unwrap_or("");
    let item = s.gallery.move_item(&id, target)?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "artwork",
        op: "move",
        album_id: Some(target.to_string()),
        artwork_id: Some(id),
        summary: format!("移动图片「{}」", item["name"].as_str().unwrap_or("图片")),
        ..Default::default()
    });
    out(json!({"item": item}))
}

#[tauri::command(async)]
pub fn gallery_delete_item(s: S<'_>, id: String) -> R {
    let prev = s.gallery.get_item(&id, false).ok().flatten();
    let prev_album = prev
        .as_ref()
        .and_then(|it| it["albumId"].as_str())
        .map(str::to_string);
    let prev_project = prev_album
        .as_deref()
        .and_then(|aid| s.gallery.find_owning_comic_project_id(aid).ok().flatten());
    s.gallery.delete_item(&id)?;
    let label = prev
        .as_ref()
        .and_then(|it| it["name"].as_str())
        .unwrap_or("图片")
        .to_string();
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "artwork",
        op: "delete",
        project_id: prev_project,
        album_id: prev_album,
        artwork_id: Some(id),
        summary: format!("删除图片「{label}」"),
        ..Default::default()
    });
    Ok(Value::Null)
}

#[tauri::command(async)]
pub fn gallery_artwork_at(s: S<'_>, id: String, version: i64) -> R {
    out(json!({"artwork": s.gallery.artwork_at(&id, version)?}))
}

#[tauri::command(async)]
pub fn gallery_rename_item(s: S<'_>, id: String, name: String) -> R {
    let item = s.gallery.rename_item(&id, &name)?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "artwork",
        op: "rename",
        album_id: item["albumId"].as_str().map(str::to_string),
        artwork_id: Some(id),
        summary: format!("重命名图片为「{name}」"),
        ..Default::default()
    });
    out(json!({"item": item}))
}

#[tauri::command(async)]
pub fn gallery_reorder_items(s: S<'_>, album_id: String, ids: Vec<String>) -> R {
    let items = s.gallery.reorder_items(&album_id, &ids)?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "artwork",
        op: "reorder",
        album_id: Some(album_id),
        summary: format!("调整目录内 {} 张图片页序", items.len()),
        ..Default::default()
    });
    out(json!({"items": items}))
}

#[tauri::command(async)]
pub fn gallery_list_docs(s: S<'_>, album_id: String) -> R {
    out(json!({"docs": s.gallery.list_docs(&album_id)?}))
}

#[tauri::command(async)]
pub fn gallery_get_doc(s: S<'_>, id: String) -> R {
    let doc = s
        .gallery
        .get_doc(&id)?
        .ok_or_else(|| DomainError::not_found("文档不存在"))?;
    out(json!({"doc": doc}))
}

#[tauri::command(async)]
pub fn gallery_create_doc(
    s: S<'_>,
    album_id: String,
    name: String,
    doc_type: Option<String>,
    content: Option<String>,
) -> R {
    let doc = s.gallery.create_doc(
        &album_id,
        &name,
        doc_type.as_deref().unwrap_or("note"),
        content.as_deref().unwrap_or(""),
    )?;
    let sync_kind = if doc["docType"].as_str() == Some("rule") {
        "rule"
    } else {
        "doc"
    };
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: sync_kind,
        op: "create",
        album_id: Some(album_id),
        doc_id: doc["id"].as_str().map(str::to_string),
        summary: format!("新建文档「{name}」"),
        ..Default::default()
    });
    out(json!({"doc": doc}))
}

#[tauri::command(async)]
pub fn gallery_update_doc(
    s: S<'_>,
    id: String,
    name: Option<String>,
    doc_type: Option<String>,
    content: Option<String>,
) -> R {
    let doc = s
        .gallery
        .update_doc(&id, name.as_deref(), doc_type.as_deref(), content.as_deref())?;
    let sync_kind = if doc["docType"].as_str() == Some("rule") {
        "rule"
    } else {
        "doc"
    };
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: sync_kind,
        op: "update",
        album_id: doc["albumId"].as_str().map(str::to_string),
        doc_id: Some(id),
        summary: format!("编辑文档「{}」", doc["name"].as_str().unwrap_or("文档")),
        ..Default::default()
    });
    out(json!({"doc": doc}))
}

#[tauri::command(async)]
pub fn gallery_move_doc(s: S<'_>, id: String, album_id: String) -> R {
    let doc = s.gallery.move_doc(&id, &album_id)?;
    let sync_kind = if doc["docType"].as_str() == Some("rule") {
        "rule"
    } else {
        "doc"
    };
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: sync_kind,
        op: "move",
        album_id: Some(album_id),
        doc_id: Some(id),
        summary: format!("移动文档「{}」", doc["name"].as_str().unwrap_or("文档")),
        ..Default::default()
    });
    out(json!({"doc": doc}))
}

#[tauri::command(async)]
pub fn gallery_delete_doc(s: S<'_>, id: String) -> R {
    let prev = s.gallery.get_doc(&id).ok().flatten();
    let prev_album = prev
        .as_ref()
        .and_then(|d| d["albumId"].as_str())
        .map(str::to_string);
    let prev_project = prev_album
        .as_deref()
        .and_then(|aid| s.gallery.find_owning_comic_project_id(aid).ok().flatten());
    s.gallery.delete_doc(&id)?;
    let sync_kind = if prev.as_ref().and_then(|d| d["docType"].as_str()) == Some("rule") {
        "rule"
    } else {
        "doc"
    };
    let label = prev
        .as_ref()
        .and_then(|d| d["name"].as_str())
        .unwrap_or("文档")
        .to_string();
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: sync_kind,
        op: "delete",
        project_id: prev_project,
        album_id: prev_album,
        doc_id: Some(id),
        summary: format!("删除文档「{label}」"),
        ..Default::default()
    });
    Ok(Value::Null)
}

#[tauri::command(async)]
pub fn gallery_export_folder(
    app: tauri::AppHandle,
    s: S<'_>,
    album_id: String,
    dest_dir: Option<String>,
    recursive: Option<bool>,
    number_pages: Option<bool>,
) -> R {
    use tauri_plugin_dialog::DialogExt;
    let target_dir = if let Some(raw) = dest_dir.filter(|d| !d.trim().is_empty()) {
        std::path::PathBuf::from(raw.trim())
    } else {
        let Some(picked) = app
            .dialog()
            .file()
            .set_title("选择导出目标文件夹")
            .blocking_pick_folder()
        else {
            return Ok(json!({"cancelled": true}));
        };
        picked
            .into_path()
            .map_err(|e| DomainError::internal(format!("无法解析导出路径：{e}")))?
    };
    let report = s.gallery.export_folder_to_disk(
        &album_id,
        &target_dir,
        recursive.unwrap_or(true),
        number_pages.unwrap_or(true),
    )?;
    Ok(report)
}

#[tauri::command(async)]
pub fn gallery_export_entries(
    app: tauri::AppHandle,
    s: S<'_>,
    item_ids: Option<Vec<String>>,
    doc_ids: Option<Vec<String>>,
    album_ids: Option<Vec<String>>,
    dest_dir: Option<String>,
    recursive: Option<bool>,
    number_pages: Option<bool>,
) -> R {
    use tauri_plugin_dialog::DialogExt;
    let items = item_ids.unwrap_or_default();
    let docs = doc_ids.unwrap_or_default();
    let albums = album_ids.unwrap_or_default();
    if items.is_empty() && docs.is_empty() && albums.is_empty() {
        return Err(DomainError::bad("未选择要导出的内容").into());
    }
    let target_dir = if let Some(raw) = dest_dir.filter(|d| !d.trim().is_empty()) {
        std::path::PathBuf::from(raw.trim())
    } else {
        let Some(picked) = app
            .dialog()
            .file()
            .set_title("选择导出目标文件夹")
            .blocking_pick_folder()
        else {
            return Ok(json!({"cancelled": true}));
        };
        picked
            .into_path()
            .map_err(|e| DomainError::internal(format!("无法解析导出路径：{e}")))?
    };
    let report = s.gallery.export_entries_to_disk(
        &items,
        &docs,
        &albums,
        &target_dir,
        recursive.unwrap_or(true),
        number_pages.unwrap_or(false),
    )?;
    Ok(report)
}

// ---------- 抽奖 ----------

#[tauri::command(async)]
pub fn lottery_get_board(s: S<'_>) -> R {
    out(json!({"board": s.lottery.board()?}))
}

#[tauri::command(async)]
pub fn lottery_put_board(s: S<'_>, body: Value) -> R {
    out(json!({"board": s.lottery.configure(&body)?}))
}

#[tauri::command(async)]
pub fn lottery_list_batches(s: S<'_>) -> R {
    out(json!({"batches": s.lottery.list_batches()?}))
}

#[tauri::command(async)]
pub fn lottery_draw(s: S<'_>, body: Value) -> R {
    let album_id = text_of(get(&body, "albumId"));
    if album_id.is_empty() {
        return Err(DomainError::bad("缺少收藏夹"));
    }
    out(json!({"batch": s.lottery.draw(&album_id, &body)?}))
}

#[tauri::command(async)]
pub fn lottery_verify(s: S<'_>, id: String) -> R {
    Ok(s.lottery.verify(&id)?)
}

#[tauri::command(async)]
pub fn lottery_remove_draw(s: S<'_>, id: String, draw_ref: String) -> R {
    out(json!({"batch": s.lottery.remove_draw(&id, &draw_ref)?}))
}

#[tauri::command(async)]
pub fn lottery_delete_batch(s: S<'_>, id: String) -> R {
    s.lottery.delete_batch(&id)?;
    Ok(Value::Null)
}

// ---------- NovelAI / 生图 ----------

#[tauri::command]
pub async fn nai_status(s: S<'_>) -> R {
    out(s.generation.token_status().await)
}

#[tauri::command]
pub async fn nai_save_token(s: S<'_>, token: Option<String>) -> R {
    out(s
        .generation
        .set_token(token.as_deref().unwrap_or(""))
        .await?)
}

#[tauri::command]
pub async fn nai_accounts(s: S<'_>) -> R {
    out(s.generation.accounts_status().await)
}

#[tauri::command(async)]
pub fn nai_account_save(s: S<'_>, id: Option<String>, patch: Option<Value>) -> R {
    let patch = patch.filter(truthy).unwrap_or_else(|| json!({}));
    out(json!({"account": s.generation.save_account(id.as_deref().unwrap_or(""), &patch)?}))
}

#[tauri::command(async)]
pub fn nai_account_delete(s: S<'_>, id: String) -> R {
    s.generation.delete_account(&id)?;
    Ok(Value::Null)
}

#[tauri::command(async)]
pub fn nai_accounts_reorder(s: S<'_>, ids: Vec<String>) -> R {
    s.generation.reorder_accounts(&ids)?;
    Ok(Value::Null)
}

#[tauri::command]
pub async fn nai_clear_token(s: S<'_>) -> R {
    out(s.generation.clear_token().await?)
}

#[tauri::command(async)]
pub fn uc_presets() -> R {
    Ok(json!({"presets": uc_presets_json()}))
}

#[tauri::command(async)]
pub fn param_sets_list(s: S<'_>) -> R {
    out(json!({"paramSets": s.generation.list_param_sets()?}))
}

#[tauri::command(async)]
pub fn param_sets_save(s: S<'_>, name: Option<String>, form: Option<Value>) -> R {
    let form = form.filter(truthy).unwrap_or_else(|| json!({}));
    out(json!({"paramSet": s.generation.save_param_set(name.as_deref().unwrap_or(""), &form)?}))
}

#[tauri::command(async)]
pub fn param_sets_update(s: S<'_>, id: String, form: Option<Value>) -> R {
    let form = form.filter(truthy).unwrap_or_else(|| json!({}));
    out(json!({"paramSet": s.generation.update_param_set(&id, &form)?}))
}

#[tauri::command(async)]
pub fn param_sets_delete(s: S<'_>, id: String) -> R {
    s.generation.delete_param_set(&id)?;
    Ok(Value::Null)
}

/// 上传底图 / 蒙版：请求体就是图片本身，后端统一转 PNG 入库。
#[tauri::command(async)]
pub fn nai_upload_blob(s: S<'_>, request: Request<'_>) -> R {
    let body = raw_body(&request)?;
    out(s.generation.store_upload(body)?)
}

#[tauri::command(async)]
pub fn nai_submit_job(s: S<'_>, body: Value) -> R {
    if !body.is_object() {
        return Err(DomainError::bad("请求格式错误"));
    }
    out(json!({"job": s.generation.enqueue(&body)?}))
}

#[tauri::command(async)]
pub fn nai_estimate(s: S<'_>, body: Value) -> R {
    Ok(s.generation.estimate(&body))
}

#[tauri::command(async)]
pub fn nai_cancel_job(s: S<'_>, id: String) -> R {
    out(json!({"job": s.generation.cancel(&id)?}))
}

#[tauri::command(async)]
pub fn nai_list_jobs(s: S<'_>) -> R {
    out(json!({"jobs": s.generation.list_jobs()?}))
}

/// 对应 SSE 流连上时的第一条 `snapshot` 消息。
#[tauri::command(async)]
pub fn nai_jobs_snapshot(s: S<'_>) -> R {
    out(json!({"type": "snapshot", "jobs": s.generation.list_jobs()?}))
}

#[tauri::command(async)]
pub fn nai_get_job(s: S<'_>, id: String) -> R {
    match s.generation.get_job(&id)? {
        Some(job) => out(json!({"job": job})),
        None => Err(DomainError::not_found("任务不存在")),
    }
}

#[tauri::command(async)]
pub fn nai_history(
    s: S<'_>,
    before: Option<i64>,
    before_id: Option<String>,
    limit: Option<i64>,
) -> R {
    out(s.generation.list_history(
        before,
        before_id.as_deref().unwrap_or(""),
        limit.unwrap_or(60),
    )?)
}

#[tauri::command(async)]
pub fn nai_history_delete(s: S<'_>, items: Value) -> R {
    if !items.is_array() {
        return Err(DomainError::bad("请求格式错误"));
    }
    Ok(json!({"removed": s.generation.delete_history(&items)?}))
}

#[tauri::command(async)]
pub fn nai_promote(s: S<'_>, body: Value) -> R {
    let album_id = text_of(get(&body, "albumId"));
    let mut hashes: Vec<Value> = {
        let a = get(&body, "tempIds");
        let src = if truthy(a) {
            a
        } else {
            get(&body, "blobHashes")
        };
        src.as_array().cloned().unwrap_or_default()
    };
    if truthy(get(&body, "tempId")) {
        hashes.insert(0, get(&body, "tempId").clone());
    }
    let hashes: Vec<String> = hashes.iter().filter(|h| truthy(h)).map(py_str).collect();
    let mut resolved: Vec<String> = Vec::new();
    for h in hashes {
        if h.chars().count() == 64 {
            resolved.push(h);
            continue;
        }
        // 任务条目 id 是 blob 哈希的前 32 位：到任务里找
        for job in s.generation.list_jobs()? {
            for item in get(&job, "items").as_array().cloned().unwrap_or_default() {
                let id_match = get(&item, "id").as_str() == Some(h.as_str());
                let prefix_match = get(&item, "blobHash")
                    .as_str()
                    .map(|b| b.starts_with(&h))
                    .unwrap_or(false);
                if id_match || prefix_match {
                    resolved.push(py_str(get(&item, "blobHash")));
                }
            }
        }
    }
    if album_id.is_empty() || resolved.is_empty() {
        return Err(DomainError::bad("缺少收藏夹或图片"));
    }
    let meta = if truthy(get(&body, "meta")) {
        get(&body, "meta").clone()
    } else {
        json!({})
    };
    out(json!({"items": s.generation.promote(&album_id, &resolved, &meta)?, "saved": true}))
}

// ---------- 媒体导航 & CF 自动过盾 ----------

#[tauri::command(async)]
pub fn media_list_sites(s: S<'_>) -> R {
    Ok(json!({ "sites": s.media.list_sites() }))
}

#[tauri::command(async)]
pub fn media_save_site(s: S<'_>, id: Option<String>, patch: Option<Value>) -> R {
    let patch = patch.filter(truthy).unwrap_or_else(|| json!({}));
    let site = s.media.save_site(id.as_deref().unwrap_or(""), &patch)?;
    Ok(json!({ "site": site, "sites": s.media.list_sites() }))
}

#[tauri::command(async)]
pub fn media_delete_site(s: S<'_>, id: String) -> R {
    s.media.delete_site(&id)?;
    Ok(json!({ "sites": s.media.list_sites() }))
}

#[tauri::command(async)]
pub fn media_reorder_sites(s: S<'_>, ids: Vec<String>) -> R {
    let sites = s.media.reorder_sites(&ids)?;
    Ok(json!({ "sites": sites }))
}

#[tauri::command]
pub async fn media_search_posts(
    app: tauri::AppHandle,
    s: S<'_>,
    site_id: String,
    query: Option<String>,
    prompt_query: Option<String>,
    page: Option<i64>,
    limit: Option<i64>,
    sort: Option<String>,
    rating: Option<String>,
    ai_type: Option<String>,
    show_r18: Option<bool>,
) -> R {
    s.media
        .search_posts_with_app(
            Some(&app),
            &site_id,
            query.as_deref().unwrap_or(""),
            prompt_query.as_deref().unwrap_or(""),
            page.unwrap_or(1),
            limit.unwrap_or(40),
            sort.as_deref().unwrap_or("new"),
            rating.as_deref().unwrap_or("all"),
            ai_type.as_deref().unwrap_or("all"),
            show_r18.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn media_suggest_tags(
    app: tauri::AppHandle,
    s: S<'_>,
    site_id: String,
    query: String,
    category: Option<String>,
) -> R {
    s.media
        .suggest_tags_with_app(
            Some(&app),
            &site_id,
            &query,
            category.as_deref().unwrap_or("all"),
        )
        .await
}

#[tauri::command]
pub async fn media_search_artists(
    app: tauri::AppHandle,
    s: S<'_>,
    site_id: Option<String>,
    name: Option<String>,
    url: Option<String>,
    order: Option<String>,
    has_tag: Option<String>,
    is_deleted: Option<String>,
    min_posts: Option<i64>,
    page: Option<i64>,
    limit: Option<i64>,
) -> R {
    s.media
        .search_artists_with_app(
            Some(&app),
            site_id.as_deref().unwrap_or("danbooru"),
            name.as_deref().unwrap_or(""),
            url.as_deref().unwrap_or(""),
            order.as_deref().unwrap_or("created_at"),
            has_tag.as_deref().unwrap_or(""),
            is_deleted.as_deref().unwrap_or(""),
            min_posts,
            page.unwrap_or(1),
            limit.unwrap_or(20),
        )
        .await
}

#[tauri::command]
pub async fn media_get_artist_preview(
    app: tauri::AppHandle,
    s: S<'_>,
    site_id: Option<String>,
    artist_name: String,
) -> R {
    s.media
        .get_artist_preview_with_app(
            Some(&app),
            site_id.as_deref().unwrap_or("danbooru"),
            &artist_name,
        )
        .await
}

#[tauri::command]
pub async fn media_get_post(
    app: tauri::AppHandle,
    s: S<'_>,
    site_id: String,
    post_id: String,
) -> R {
    s.media
        .get_post_with_app(Some(&app), &site_id, &post_id)
        .await
}

#[tauri::command]
pub async fn media_fetch_url(
    app: tauri::AppHandle,
    s: S<'_>,
    url: String,
    site_id: Option<String>,
) -> R {
    s.media
        .fetch_by_url_with_app(Some(&app), &url, site_id.as_deref())
        .await
}

#[tauri::command(async)]
pub fn media_open_cf_verify(app: tauri::AppHandle, s: S<'_>, site_id: String) -> R {
    s.media.open_cf_verify(&app, &site_id)
}

#[tauri::command]
pub async fn media_check_cf_status(app: tauri::AppHandle, s: S<'_>, site_id: String) -> R {
    s.media.check_cf_status(&app, &site_id).await
}

#[tauri::command]
pub async fn media_import_to_album(
    app: tauri::AppHandle,
    s: S<'_>,
    album_id: String,
    site_id: String,
    image_url: String,
    meta: Option<Value>,
) -> R {
    let (bytes, _content_type) = s
        .media
        .fetch_remote_bytes(Some(&app), &site_id, &image_url)
        .await?;
    let svc = s.inner().clone();
    let meta = meta.filter(truthy).unwrap_or_else(|| json!({}));
    let item = tauri::async_runtime::spawn_blocking(move || {
        svc.gallery.import_bytes(
            &album_id,
            &bytes,
            &meta,
            ImportOptions {
                thumb: None,
                command_id: None,
                item_id: None,
            },
        )
    })
    .await
    .map_err(|e| DomainError::internal(format!("任务异常：{e}")))??;
    out(json!({ "item": item }))
}

#[tauri::command(async)]
pub fn open_external_url(url: String) -> R {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(DomainError::bad("仅支持打开 http/https 链接"));
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(trimmed).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(trimmed).spawn();
    }
    Ok(json!({ "opened": true }))
}

// ---------- 漫画气泡检测模型与字体管理 ----------

#[tauri::command]
pub fn comic_models_status(s: S<'_>) -> R {
    let models = crate::contexts::comic::detector::list_models_status(&s.data_dir);
    let fonts = crate::contexts::comic::typesetter::list_available_fonts(&s.data_dir);
    let models_dir = crate::contexts::comic::detector::models_dir(&s.data_dir);
    let fonts_dir = crate::contexts::comic::typesetter::fonts_dir(&s.data_dir);
    Ok(json!({
        "models": models,
        "fonts": fonts,
        "modelsDir": models_dir.to_string_lossy(),
        "fontsDir": fonts_dir.to_string_lossy(),
    }))
}

#[tauri::command]
pub async fn comic_model_download(s: S<'_>, model_id: String) -> R {
    let mode = s.settings.value("network", "proxyMode");
    let (proxy_url, no_proxy) = match mode.as_str().unwrap_or("system") {
        "none" => (None, true),
        "custom" => (
            s.settings
                .value("network", "proxyUrl")
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from),
            false,
        ),
        _ => (None, false),
    };
    crate::contexts::comic::detector::download_model(
        &s.data_dir,
        &model_id,
        proxy_url.as_deref(),
        no_proxy,
    )
    .await
    .map_err(DomainError::internal)?;
    comic_models_status(s)
}

#[tauri::command]
pub fn comic_model_delete(s: S<'_>, model_id: String) -> R {
    crate::contexts::comic::detector::delete_model(&s.data_dir, &model_id)
        .map_err(DomainError::internal)?;
    comic_models_status(s)
}

#[tauri::command]
pub fn comic_open_dir(s: S<'_>, kind: String) -> R {
    let dir = match kind.as_str() {
        "models" => crate::contexts::comic::detector::models_dir(&s.data_dir),
        "fonts" => crate::contexts::comic::typesetter::fonts_dir(&s.data_dir),
        _ => return Err(DomainError::bad("仅支持打开 models 或 fonts 目录")),
    };
    std::fs::create_dir_all(&dir).map_err(|e| DomainError::internal(format!("创建目录失败：{e}")))?;
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    }
    Ok(json!({ "opened": true, "path": dir.to_string_lossy() }))
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderComicBubblesArgs {
    pub source_blob_hash: String,
    #[serde(default)]
    pub bubbles: Vec<crate::contexts::agent::ai::agent::tools::comic_typeset::EditableBubbleItem>,
    #[serde(default)]
    pub font: Option<String>,
    /// `"preview"`（默认） | `"save_new"` | `"replace"`
    #[serde(default)]
    pub save_mode: Option<String>,
    #[serde(default)]
    pub target_album_id: Option<String>,
    #[serde(default)]
    pub replace_artwork_id: Option<String>,
    #[serde(default)]
    pub save_name: Option<String>,
}

#[tauri::command(async)]
pub fn comic_render_bubbles(s: S<'_>, args: RenderComicBubblesArgs) -> R {
    let clean_source = args
        .source_blob_hash
        .trim()
        .trim_start_matches("wb://")
        .trim_start_matches("/api/blobs/")
        .trim_start_matches("api/blobs/")
        .to_ascii_lowercase();
    if clean_source.is_empty() {
        return Err(DomainError::bad("缺少无字纯底图 sourceBlobHash"));
    }
    let src_bytes = s
        .kernel
        .blobs
        .get(&clean_source)
        .ok_or_else(|| DomainError::not_found("原底图 Blob 不存在，无法重绘气泡"))?;

    let default_dir = s
        .settings
        .value("comic", "defaultDirection")
        .as_str()
        .unwrap_or("auto")
        .to_string();
    let cfg_font = s
        .settings
        .value("comic", "font")
        .as_str()
        .unwrap_or("")
        .to_string();
    let default_stroke = s.settings.value_bool("comic", "defaultStroke", false);
    let font_choice = args
        .font
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or(cfg_font);

    let (out_png, w, h, drawn_info) =
        crate::contexts::agent::ai::agent::tools::comic_typeset::render_comic_bubbles_png(
            &src_bytes,
            &args.bubbles,
            &font_choice,
            &default_dir,
            default_stroke,
            &s.data_dir,
        )
        .map_err(DomainError::bad)?;

    let comic_bubbles = json!({
        "sourceBlobHash": clean_source,
        "font": font_choice,
        "bubbles": args.bubbles,
    });
    let mode = args
        .save_mode
        .as_deref()
        .unwrap_or("preview")
        .trim()
        .to_ascii_lowercase();

    if mode == "preview" {
        let preview_hash = s
            .kernel
            .blobs
            .put(&crate::kernel::blobs::Bucket::Inputs, &out_png)?;
        let url = format!("{}/blobs/{preview_hash}", crate::assets::base());
        return Ok(json!({
            "blobHash": preview_hash,
            "url": url,
            "width": w,
            "height": h,
            "drawnCount": drawn_info.len(),
            "drawn": drawn_info,
            "comicBubbles": comic_bubbles,
        }));
    }

    let (rec, _job) = s
        .generation
        .record_studio_derived_image(&out_png, "comic_draw_bubbles", Some(&clean_source))?;
    let digest = rec["blobHash"].as_str().unwrap_or("").to_string();
    let url = rec["url"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("{}/blobs/{digest}", crate::assets::base()));
    let meta_override = Some(json!({ "params": { "comicBubbles": comic_bubbles } }));

    if mode == "replace" {
        let rid = args
            .replace_artwork_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| DomainError::bad("覆盖更新需要提供 replaceArtworkId"))?;
        let saved = s
            .gallery
            .replace_artwork_with_blob(rid, &digest, meta_override)?;
        let album_id = saved["albumId"].as_str().map(str::to_string);
        s.agent.project_sync.record_user_change(ProjectSyncChange {
            kind: "artwork",
            op: "update",
            album_id: album_id.clone(),
            artwork_id: saved["id"].as_str().map(str::to_string),
            summary: format!("二次编辑气泡并更新「{}」", saved["name"].as_str().unwrap_or("嵌字成图")),
            ..Default::default()
        });
        return out(json!({
            "blobHash": digest,
            "url": url,
            "width": w,
            "height": h,
            "drawnCount": drawn_info.len(),
            "drawn": drawn_info,
            "comicBubbles": comic_bubbles,
            "item": saved,
        }));
    }

    // mode == "save_new"
    let target_album = args
        .target_album_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| DomainError::bad("另存到图库需要提供 targetAlbumId"))?;
    let save_name = args
        .save_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let saved = s
        .gallery
        .import_existing_blob(target_album, &digest, save_name, meta_override)?;
    s.agent.project_sync.record_user_change(ProjectSyncChange {
        kind: "artwork",
        op: "create",
        album_id: Some(target_album.to_string()),
        artwork_id: saved["id"].as_str().map(str::to_string),
        summary: format!("二次编辑气泡并另存「{}」", saved["name"].as_str().unwrap_or("嵌字成图")),
        ..Default::default()
    });
    out(json!({
        "blobHash": digest,
        "url": url,
        "width": w,
        "height": h,
        "drawnCount": drawn_info.len(),
        "drawn": drawn_info,
        "comicBubbles": comic_bubbles,
        "item": saved,
    }))
}

#[tauri::command(async)]
pub fn comic_lookup_bubbles(
    s: S<'_>,
    artwork_id: Option<String>,
    blob_hash: Option<String>,
) -> R {
    let aid = artwork_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let mut bhash = blob_hash
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);

    if let Some(id) = aid {
        if let Ok(Some(item)) = s.gallery.get_item(id, false) {
            if let Some(cb) = item
                .get("params")
                .and_then(|p| p.get("comicBubbles"))
                .filter(|v| v.is_object())
            {
                return Ok(json!({ "found": true, "comicBubbles": cb }));
            }
            if bhash.is_none() {
                bhash = item
                    .get("hash")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string);
            }
        }
    }

    if let Some(mut recovered) = s
        .agent
        .store
        .find_comic_bubbles_for_artwork(aid, bhash.as_deref())
    {
        let mut src_hash = recovered
            .get("sourceBlobHash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .trim_start_matches("wb://")
            .trim_start_matches("/api/blobs/")
            .trim_start_matches("api/blobs/")
            .to_ascii_lowercase();
        if src_hash.is_empty() {
            if let Some(src_aid) = recovered
                .get("sourceArtworkId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                if let Ok(Some(src_item)) = s.gallery.get_item(src_aid, false) {
                    if let Some(h) = src_item.get("hash").and_then(Value::as_str) {
                        src_hash = h.trim().to_ascii_lowercase();
                    }
                }
            }
        }
        if !src_hash.is_empty() && s.kernel.blobs.get(&src_hash).is_some() {
            if let Some(obj) = recovered.as_object_mut() {
                obj.insert("sourceBlobHash".into(), json!(src_hash));
                obj.remove("sourceArtworkId");
            }
            return Ok(json!({ "found": true, "comicBubbles": recovered }));
        }
    }

    Ok(json!({ "found": false, "comicBubbles": null }))
}
