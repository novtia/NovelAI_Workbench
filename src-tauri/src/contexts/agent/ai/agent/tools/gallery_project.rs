//! `GalleryProject` 工具：创建与管理图库漫画项目、多级子目录、项目文本文档（脚本/分镜/角色设定）以及页面归档排序。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::agent::rollback::{capture_album_subtree, TurnOpRecorder};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;
use crate::util::to_client;

pub const TOOL_NAME: &str = "GalleryProject";

pub struct GalleryProjectTool {
    spec: ToolSpec,
    gallery: Arc<GalleryService>,
    generation: Arc<GenerationService>,
    recorder: Option<TurnOpRecorder>,
}

impl GalleryProjectTool {
    pub fn new(
        gallery: Arc<GalleryService>,
        generation: Arc<GenerationService>,
        recorder: Option<TurnOpRecorder>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "图库工作台与漫画项目管理工具：创建漫画项目（可选一键初始化角色设定/脚本分镜/第01话原图与嵌字目录）、新建/重命名/移动/删除多级子目录、读写项目内脚本/分镜/角色设定 Markdown 文档，以及将生图/嵌字成图归档至指定目录并调整页码顺序。".into(),
                schema: json!({
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "get_tree",
                                "create_project",
                                "create_folder",
                                "rename_folder",
                                "move_folder",
                                "delete_folder",
                                "list_docs",
                                "read_doc",
                                "write_doc",
                                "delete_doc",
                                "archive_image",
                                "move_artwork",
                                "rename_artwork",
                                "reorder_artworks"
                            ],
                            "description": "操作类型：get_tree 查看目录树；create_project 新建漫画项目；create_folder/rename_folder/move_folder/delete_folder 管理目录；list_docs/read_doc/write_doc/delete_doc 读写项目文档；archive_image 归档工作台图片；move_artwork/rename_artwork/reorder_artworks 整理页面。"
                        },
                        "project_id": {
                            "type": "string",
                            "description": "可选：get_tree 时指定某个漫画项目或目录 ID；留空返回全部图库目录树。"
                        },
                        "album_id": {
                            "type": "string",
                            "description": "目标目录/收藏夹 ID（rename_folder / move_folder / delete_folder / list_docs / write_doc / archive_image / reorder_artworks 使用）。"
                        },
                        "parent_id": {
                            "type": "string",
                            "description": "父目录 ID（create_folder / move_folder 时使用；留空表示顶层）。"
                        },
                        "name": {
                            "type": "string",
                            "description": "项目名、目录名、文档名或图片归档文件名。"
                        },
                        "description": {
                            "type": "string",
                            "description": "漫画项目简介（create_project 可选）。"
                        },
                        "reading_direction": {
                            "type": "string",
                            "enum": ["rtl", "ltr", "webtoon"],
                            "description": "漫画阅读方向：rtl=日漫从右到左（默认），ltr=从左到右，webtoon=条漫纵向连读。"
                        },
                        "with_template": {
                            "type": "boolean",
                            "description": "create_project 时是否自动创建标准子目录（角色设定、脚本分镜、第01话/原图、第01话/嵌字成图），默认 true。"
                        },
                        "doc_id": {
                            "type": "string",
                            "description": "文档 ID（read_doc / write_doc 更新已有文档 / delete_doc 使用）。"
                        },
                        "doc_type": {
                            "type": "string",
                            "enum": ["script", "storyboard", "character", "note"],
                            "description": "文档类型：script=脚本、storyboard=分镜、character=角色设定、note=笔记。"
                        },
                        "content": {
                            "type": "string",
                            "description": "文档 Markdown / 纯文本内容（write_doc 使用）。"
                        },
                        "blob_hash": {
                            "type": "string",
                            "description": "archive_image 的图片来源：64 位 SHA-256、wb:// 地址、/api/blobs/... 或 \"latest\"（最近一张生图/成图）。"
                        },
                        "artwork_id": {
                            "type": "string",
                            "description": "图片作品 ID（move_artwork / rename_artwork 使用）。"
                        },
                        "target_album_id": {
                            "type": "string",
                            "description": "move_artwork 时的目标目录 ID。"
                        },
                        "ordered_ids": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "reorder_artworks 时的作品 ID 顺序列表（按页码从前到后）。"
                        }
                    }
                }),
                read_only: false,
                concurrency_safe: false,
            },
            gallery,
            generation,
            recorder,
        }
    }

    fn resolve_latest_blob(&self) -> Option<String> {
        let hist = self.generation.list_history(None, "", 10).ok()?;
        let jobs = hist.get("items").and_then(Value::as_array)?;
        for job in jobs {
            if let Some(items) = job["items"].as_array() {
                for it in items {
                    if let Some(h) = it["blobHash"].as_str().filter(|s| !s.is_empty()) {
                        return Some(h.to_string());
                    }
                }
            }
        }
        None
    }
}

impl Tool for GalleryProjectTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        let valid = matches!(
            action,
            "get_tree"
                | "create_project"
                | "create_folder"
                | "rename_folder"
                | "move_folder"
                | "delete_folder"
                | "list_docs"
                | "read_doc"
                | "write_doc"
                | "delete_doc"
                | "archive_image"
                | "move_artwork"
                | "rename_artwork"
                | "reorder_artworks"
        );
        if !valid {
            return Err(AppError::Invalid(format!(
                "GalleryProject: 不支持的 action `{action}`"
            )));
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let inp = &invocation.input;
            let s = |k: &str| -> String {
                inp.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            let action = s("action");
            match action.as_str() {
                "get_tree" => {
                    let root = s("project_id");
                    let root_opt = if root.is_empty() {
                        let a = s("album_id");
                        if a.is_empty() { None } else { Some(a) }
                    } else {
                        Some(root)
                    };
                    match self.gallery.get_album_tree(root_opt.as_deref()) {
                        Ok(tree) => Ok(ToolResult::ok(tree)),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "create_project" => {
                    let name = s("name");
                    if name.is_empty() {
                        return Ok(ToolResult::error("create_project 需要提供 name"));
                    }
                    let desc = s("description");
                    let dir = s("reading_direction");
                    let with_tpl = inp
                        .get("with_template")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    match self.gallery.create_comic_project(
                        &name,
                        &desc,
                        if dir.is_empty() { "rtl" } else { &dir },
                        with_tpl,
                    ) {
                        Ok(res) => {
                            if let Some(rec) = &self.recorder {
                                let root_id = res["album"]["id"]
                                    .as_str()
                                    .or_else(|| res["project"]["id"].as_str())
                                    .unwrap_or("");
                                let mut ids = Vec::new();
                                if !root_id.is_empty() {
                                    ids.push(json!(root_id));
                                }
                                let mut after = capture_album_subtree(&self.gallery, root_id)
                                    .unwrap_or_else(|| json!({}));
                                after["albumIds"] = Value::Array(ids);
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "album_create",
                                    format!("新建漫画项目「{name}」"),
                                    None,
                                    Some(&after),
                                );
                            }
                            Ok(ToolResult::ok(res))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "create_folder" => {
                    let name = s("name");
                    if name.is_empty() {
                        return Ok(ToolResult::error("create_folder 需要提供 name"));
                    }
                    let parent_id = s("parent_id");
                    match self.gallery.create_album_ex(
                        &name,
                        &parent_id,
                        "",
                        json!({}),
                        None,
                        false,
                        false,
                    ) {
                        Ok(album) => {
                            if let Some(rec) = &self.recorder {
                                let aid = album["id"].as_str().unwrap_or("");
                                let after = json!({
                                    "albumIds": [aid],
                                    "albums": [album],
                                    "docs": [],
                                    "artworks": [],
                                });
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "album_create",
                                    format!("新建目录「{name}」"),
                                    None,
                                    Some(&after),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "album": album })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "rename_folder" => {
                    let album_id = s("album_id");
                    let name = s("name");
                    if album_id.is_empty() || name.is_empty() {
                        return Ok(ToolResult::error("rename_folder 需要提供 album_id 和 name"));
                    }
                    let prev_name = self
                        .gallery
                        .get_album(&album_id)
                        .ok()
                        .flatten()
                        .and_then(|a| a["name"].as_str().map(str::to_string));
                    match self.gallery.rename_album(&album_id, &name) {
                        Ok(album) => {
                            if let (Some(rec), Some(old_name)) = (&self.recorder, prev_name) {
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "album_rename",
                                    format!("重命名目录「{old_name}」→「{name}」"),
                                    Some(&json!({ "albumId": album_id, "name": old_name })),
                                    Some(&json!({ "albumId": album_id, "name": name })),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "album": album })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "move_folder" => {
                    let album_id = s("album_id");
                    if album_id.is_empty() {
                        return Ok(ToolResult::error("move_folder 需要提供 album_id"));
                    }
                    let parent_id = s("parent_id");
                    let prev = self.gallery.get_album(&album_id).ok().flatten();
                    let prev_parent = prev
                        .as_ref()
                        .and_then(|a| a["parentId"].as_str())
                        .unwrap_or("")
                        .to_string();
                    let prev_name = prev
                        .as_ref()
                        .and_then(|a| a["name"].as_str())
                        .unwrap_or(&album_id)
                        .to_string();
                    match self.gallery.move_album(&album_id, &parent_id, None) {
                        Ok(album) => {
                            if let Some(rec) = &self.recorder {
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "album_move",
                                    format!("移动目录「{prev_name}」"),
                                    Some(&json!({ "albumId": album_id, "parentId": prev_parent })),
                                    Some(&json!({ "albumId": album_id, "parentId": parent_id })),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "album": album })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "delete_folder" => {
                    let album_id = s("album_id");
                    if album_id.is_empty() {
                        return Ok(ToolResult::error("delete_folder 需要提供 album_id"));
                    }
                    let before_subtree = capture_album_subtree(&self.gallery, &album_id);
                    let folder_name = before_subtree
                        .as_ref()
                        .and_then(|v| v["albums"][0]["name"].as_str())
                        .unwrap_or(&album_id)
                        .to_string();
                    match self.gallery.delete_album(&album_id) {
                        Ok(()) => {
                            if let Some(rec) = &self.recorder {
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "album_delete",
                                    format!("删除目录「{folder_name}」"),
                                    before_subtree.as_ref(),
                                    Some(&json!({ "albumId": album_id })),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "deleted": true, "albumId": album_id })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "list_docs" => {
                    let album_id = s("album_id");
                    if album_id.is_empty() {
                        return Ok(ToolResult::error("list_docs 需要提供 album_id"));
                    }
                    match self.gallery.list_docs(&album_id) {
                        Ok(docs) => Ok(ToolResult::ok(json!({ "albumId": album_id, "docs": docs }))),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "read_doc" => {
                    let doc_id = s("doc_id");
                    if doc_id.is_empty() {
                        return Ok(ToolResult::error("read_doc 需要提供 doc_id"));
                    }
                    match self.gallery.get_doc(&doc_id) {
                        Ok(Some(doc)) => Ok(ToolResult::ok(json!({ "doc": doc }))),
                        Ok(None) => Ok(ToolResult::error("文档不存在")),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "write_doc" => {
                    let doc_id = s("doc_id");
                    let name = s("name");
                    let doc_type = s("doc_type");
                    let content = inp.get("content").and_then(Value::as_str);
                    if !doc_id.is_empty() {
                        let before_doc = self.gallery.get_doc(&doc_id).ok().flatten();
                        match self.gallery.update_doc(
                            &doc_id,
                            if name.is_empty() { None } else { Some(&name) },
                            if doc_type.is_empty() { None } else { Some(&doc_type) },
                            content,
                        ) {
                            Ok(doc) => {
                                if let Some(rec) = &self.recorder {
                                    let label_name = doc["name"].as_str().unwrap_or(&doc_id);
                                    let before_val = before_doc.as_ref().map(|d| {
                                        json!({
                                            "docId": doc_id,
                                            "albumId": d["albumId"],
                                            "name": d["name"],
                                            "docType": d["docType"],
                                            "content": d["content"],
                                        })
                                    });
                                    let after_val = json!({
                                        "docId": doc_id,
                                        "albumId": doc["albumId"],
                                        "name": doc["name"],
                                        "docType": doc["docType"],
                                        "content": doc["content"],
                                    });
                                    rec.record_ctx(
                                        invocation.context,
                                        TOOL_NAME,
                                        "doc_update",
                                        format!("修改文档「{label_name}」"),
                                        before_val.as_ref(),
                                        Some(&after_val),
                                    );
                                }
                                return Ok(ToolResult::ok(json!({ "doc": doc })));
                            }
                            Err(e) => return Ok(ToolResult::error(e.to_string())),
                        }
                    }
                    let album_id = s("album_id");
                    if album_id.is_empty() || name.is_empty() {
                        return Ok(ToolResult::error(
                            "write_doc 新建文档需要提供 album_id 和 name（或提供 doc_id 更新已有文档）",
                        ));
                    }
                    // 若同目录已有同名文档，自动更新以避免重复创建
                    if let Ok(existing_list) = self.gallery.list_docs(&album_id) {
                        if let Some(found) = existing_list
                            .iter()
                            .find(|d| d["name"].as_str() == Some(name.as_str()))
                        {
                            if let Some(eid) = found["id"].as_str() {
                                let before_val = json!({
                                    "docId": eid,
                                    "albumId": found["albumId"],
                                    "name": found["name"],
                                    "docType": found["docType"],
                                    "content": found["content"],
                                });
                                match self.gallery.update_doc(
                                    eid,
                                    Some(&name),
                                    if doc_type.is_empty() { None } else { Some(&doc_type) },
                                    content,
                                ) {
                                    Ok(doc) => {
                                        if let Some(rec) = &self.recorder {
                                            let after_val = json!({
                                                "docId": eid,
                                                "albumId": doc["albumId"],
                                                "name": doc["name"],
                                                "docType": doc["docType"],
                                                "content": doc["content"],
                                            });
                                            rec.record_ctx(
                                                invocation.context,
                                                TOOL_NAME,
                                                "doc_update",
                                                format!("修改文档「{name}」"),
                                                Some(&before_val),
                                                Some(&after_val),
                                            );
                                        }
                                        return Ok(ToolResult::ok(json!({ "doc": doc, "updated": true })));
                                    }
                                    Err(e) => return Ok(ToolResult::error(e.to_string())),
                                }
                            }
                        }
                    }
                    match self.gallery.create_doc(
                        &album_id,
                        &name,
                        if doc_type.is_empty() { "note" } else { &doc_type },
                        content.unwrap_or(""),
                    ) {
                        Ok(doc) => {
                            if let Some(rec) = &self.recorder {
                                let after_val = json!({
                                    "docId": doc["id"],
                                    "albumId": doc["albumId"],
                                    "name": doc["name"],
                                    "docType": doc["docType"],
                                    "content": doc["content"],
                                });
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "doc_create",
                                    format!("新建文档「{name}」"),
                                    None,
                                    Some(&after_val),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "doc": doc, "created": true })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "delete_doc" => {
                    let doc_id = s("doc_id");
                    if doc_id.is_empty() {
                        return Ok(ToolResult::error("delete_doc 需要提供 doc_id"));
                    }
                    let before_doc = self.gallery.get_doc(&doc_id).ok().flatten();
                    match self.gallery.delete_doc(&doc_id) {
                        Ok(()) => {
                            if let Some(rec) = &self.recorder {
                                let label_name = before_doc
                                    .as_ref()
                                    .and_then(|d| d["name"].as_str())
                                    .unwrap_or(&doc_id);
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "doc_delete",
                                    format!("删除文档「{label_name}」"),
                                    before_doc.as_ref(),
                                    Some(&json!({ "docId": doc_id })),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "deleted": true, "docId": doc_id })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "archive_image" => {
                    let album_id = s("album_id");
                    let raw_hash = s("blob_hash");
                    if album_id.is_empty() || raw_hash.is_empty() {
                        return Ok(ToolResult::error(
                            "archive_image 需要提供 album_id 和 blob_hash",
                        ));
                    }
                    let hash = if raw_hash.eq_ignore_ascii_case("latest") {
                        match self.resolve_latest_blob() {
                            Some(h) => h,
                            None => return Ok(ToolResult::error("未找到最近的生图记录")),
                        }
                    } else {
                        raw_hash
                    };
                    let name = s("name");
                    match self.gallery.import_existing_blob(
                        &album_id,
                        &hash,
                        if name.is_empty() { None } else { Some(&name) },
                        None,
                    ) {
                        Ok(item) => {
                            if let Some(rec) = &self.recorder {
                                let label_name = item["name"].as_str().unwrap_or("图片");
                                let after_val = json!({
                                    "artworkId": item["id"],
                                    "albumId": album_id,
                                    "blobHash": item["hash"],
                                    "name": label_name,
                                });
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "artwork_create",
                                    format!("归档图片「{label_name}」"),
                                    None,
                                    Some(&after_val),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "item": to_client(item) })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "move_artwork" => {
                    let artwork_id = s("artwork_id");
                    let target = {
                        let t = s("target_album_id");
                        if t.is_empty() { s("album_id") } else { t }
                    };
                    if artwork_id.is_empty() || target.is_empty() {
                        return Ok(ToolResult::error(
                            "move_artwork 需要提供 artwork_id 和 target_album_id",
                        ));
                    }
                    let prev_item = self.gallery.get_item(&artwork_id, false).ok().flatten();
                    match self.gallery.move_item(&artwork_id, &target) {
                        Ok(item) => {
                            if let (Some(rec), Some(prev)) = (&self.recorder, prev_item) {
                                let label_name = prev["name"].as_str().unwrap_or(&artwork_id);
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "artwork_move",
                                    format!("移动图片「{label_name}」"),
                                    Some(&json!({ "artworkId": artwork_id, "albumId": prev["albumId"] })),
                                    Some(&json!({ "artworkId": artwork_id, "albumId": target })),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "item": to_client(item) })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "rename_artwork" => {
                    let artwork_id = s("artwork_id");
                    let name = s("name");
                    if artwork_id.is_empty() || name.is_empty() {
                        return Ok(ToolResult::error(
                            "rename_artwork 需要提供 artwork_id 和 name",
                        ));
                    }
                    let prev_name = self
                        .gallery
                        .get_item(&artwork_id, false)
                        .ok()
                        .flatten()
                        .and_then(|it| it["name"].as_str().map(str::to_string));
                    match self.gallery.rename_item(&artwork_id, &name) {
                        Ok(item) => {
                            if let (Some(rec), Some(old_name)) = (&self.recorder, prev_name) {
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "artwork_rename",
                                    format!("重命名图片「{old_name}」→「{name}」"),
                                    Some(&json!({ "artworkId": artwork_id, "name": old_name })),
                                    Some(&json!({ "artworkId": artwork_id, "name": name })),
                                );
                            }
                            Ok(ToolResult::ok(json!({ "item": to_client(item) })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "reorder_artworks" => {
                    let album_id = s("album_id");
                    let ids: Vec<String> = inp
                        .get("ordered_ids")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|x| !x.is_empty())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    if album_id.is_empty() || ids.is_empty() {
                        return Ok(ToolResult::error(
                            "reorder_artworks 需要提供 album_id 和 ordered_ids",
                        ));
                    }
                    let prev_ids: Vec<String> = self
                        .gallery
                        .list_items(&album_id, false, None, 0, "manual")
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|it| it["id"].as_str().map(str::to_string))
                        .collect();
                    match self.gallery.reorder_items(&album_id, &ids) {
                        Ok(items) => {
                            if let Some(rec) = &self.recorder {
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "artwork_reorder",
                                    format!("调整目录内 {} 张图片顺序", items.len()),
                                    Some(&json!({ "albumId": album_id, "orderedIds": prev_ids })),
                                    Some(&json!({ "albumId": album_id, "orderedIds": ids })),
                                );
                            }
                            Ok(ToolResult::ok(json!({
                                "albumId": album_id,
                                "count": items.len(),
                            })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                _ => Ok(ToolResult::error("未知操作")),
            }
        })
    }
}
