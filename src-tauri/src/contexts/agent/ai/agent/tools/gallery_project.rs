//! `GalleryProject` 工具：创建与管理图库漫画项目、多级子目录、项目文本文档（脚本/分镜/角色设定）以及页面归档排序。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::agent::project_sync::{ProjectSyncChange, ProjectSyncHub};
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
    project_sync: Option<Arc<ProjectSyncHub>>,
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
                            "enum": ["script", "storyboard", "character", "rule", "note"],
                            "description": "文档类型：script=脚本、storyboard=分镜、character=角色设定、rule=项目规则（选中该项目对话时自动注入系统提示词）、note=笔记。"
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
            project_sync: None,
        }
    }

    pub fn with_project_sync(mut self, sync: Arc<ProjectSyncHub>) -> Self {
        self.project_sync = Some(sync);
        self
    }

    fn emit_sync(&self, change: ProjectSyncChange) {
        if let Some(sync) = &self.project_sync {
            sync.emit_agent_change(change);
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
            let bound_project_id = invocation
                .context
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let ensure_album = |aid: &str| -> Result<(), String> {
                super::ensure_album_in_bound_project(&self.gallery, invocation.context, aid)
            };
            match action.as_str() {
                "get_tree" => {
                    let root = s("project_id");
                    let requested = if root.is_empty() {
                        let a = s("album_id");
                        if a.is_empty() { None } else { Some(a) }
                    } else {
                        Some(root)
                    };
                    let root_opt = if let Some(bound_pid) = bound_project_id {
                        match requested {
                            Some(req_id) => {
                                if let Err(msg) = ensure_album(&req_id) {
                                    return Ok(ToolResult::error(msg));
                                }
                                Some(req_id)
                            }
                            None => Some(bound_pid.to_string()),
                        }
                    } else {
                        requested
                    };
                    match self.gallery.get_album_tree(root_opt.as_deref()) {
                        Ok(tree) => Ok(ToolResult::ok(tree)),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "create_project" => {
                    if let Some(bound_pid) = bound_project_id {
                        return Ok(ToolResult::error(format!(
                            "权限拒绝：当前会话已锁定漫画项目（project_id: {bound_pid}），禁止新建其他漫画项目。如需创建新项目，请先在输入框将项目切换为「无项目」。"
                        )));
                    }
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
                            let root_id_sync = res["album"]["id"]
                                .as_str()
                                .or_else(|| res["project"]["id"].as_str())
                                .unwrap_or("")
                                .to_string();
                            self.emit_sync(ProjectSyncChange {
                                kind: "album",
                                op: "create",
                                project_id: (!root_id_sync.is_empty()).then_some(root_id_sync.clone()),
                                album_id: (!root_id_sync.is_empty()).then_some(root_id_sync),
                                album_kind: Some("comicProject".into()),
                                summary: format!("新建漫画项目「{name}」"),
                                ..Default::default()
                            });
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
                    let mut parent_id = s("parent_id");
                    if let Some(bound_pid) = bound_project_id {
                        if parent_id.is_empty() {
                            parent_id = bound_pid.to_string();
                        } else if let Err(msg) = ensure_album(&parent_id) {
                            return Ok(ToolResult::error(msg));
                        }
                    }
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
                            let aid_sync = album["id"].as_str().unwrap_or("").to_string();
                            self.emit_sync(ProjectSyncChange {
                                kind: "album",
                                op: "create",
                                album_id: (!aid_sync.is_empty()).then_some(aid_sync),
                                summary: format!("新建目录「{name}」"),
                                ..Default::default()
                            });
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
                    if let Err(msg) = ensure_album(&album_id) {
                        return Ok(ToolResult::error(msg));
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "album",
                                op: "rename",
                                album_id: Some(album_id.clone()),
                                summary: format!("重命名目录为「{name}」"),
                                ..Default::default()
                            });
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
                    let mut parent_id = s("parent_id");
                    if let Some(bound_pid) = bound_project_id {
                        if album_id == bound_pid {
                            return Ok(ToolResult::error(
                                "权限拒绝：禁止移动当前已锁定的漫画项目根目录本身。",
                            ));
                        }
                        if let Err(msg) = ensure_album(&album_id) {
                            return Ok(ToolResult::error(msg));
                        }
                        if parent_id.is_empty() {
                            parent_id = bound_pid.to_string();
                        } else if let Err(msg) = ensure_album(&parent_id) {
                            return Ok(ToolResult::error(msg));
                        }
                    }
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "album",
                                op: "move",
                                album_id: Some(album_id.clone()),
                                summary: format!("移动目录「{prev_name}」"),
                                ..Default::default()
                            });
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
                    if let Some(bound_pid) = bound_project_id {
                        if album_id == bound_pid {
                            return Ok(ToolResult::error(
                                "权限拒绝：禁止删除当前已锁定的漫画项目根目录本身。",
                            ));
                        }
                        if let Err(msg) = ensure_album(&album_id) {
                            return Ok(ToolResult::error(msg));
                        }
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "album",
                                op: "delete",
                                project_id: bound_project_id.map(str::to_string),
                                album_id: Some(album_id.clone()),
                                summary: format!("删除目录「{folder_name}」"),
                                ..Default::default()
                            });
                            Ok(ToolResult::ok(json!({ "deleted": true, "albumId": album_id })))
                        }
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "list_docs" => {
                    let mut album_id = s("album_id");
                    if album_id.is_empty() {
                        if let Some(bound_pid) = bound_project_id {
                            album_id = bound_pid.to_string();
                        } else {
                            return Ok(ToolResult::error("list_docs 需要提供 album_id"));
                        }
                    }
                    if let Err(msg) = ensure_album(&album_id) {
                        return Ok(ToolResult::error(msg));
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
                        Ok(Some(doc)) => {
                            if let Err(msg) = ensure_album(doc["albumId"].as_str().unwrap_or("")) {
                                return Ok(ToolResult::error(msg));
                            }
                            Ok(ToolResult::ok(json!({ "doc": doc })))
                        }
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
                        if let Some(ref existing) = before_doc {
                            if let Err(msg) =
                                ensure_album(existing["albumId"].as_str().unwrap_or(""))
                            {
                                return Ok(ToolResult::error(msg));
                            }
                        } else if bound_project_id.is_some() {
                            return Ok(ToolResult::error("文档不存在"));
                        }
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
                                let sync_kind = if doc["docType"].as_str() == Some("rule") {
                                    "rule"
                                } else {
                                    "doc"
                                };
                                self.emit_sync(ProjectSyncChange {
                                    kind: sync_kind,
                                    op: "update",
                                    album_id: doc["albumId"].as_str().map(str::to_string),
                                    doc_id: Some(doc_id.clone()),
                                    summary: format!(
                                        "修改文档「{}」",
                                        doc["name"].as_str().unwrap_or(&doc_id)
                                    ),
                                    ..Default::default()
                                });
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
                    if let Err(msg) = ensure_album(&album_id) {
                        return Ok(ToolResult::error(msg));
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
                                        let sync_kind = if doc["docType"].as_str() == Some("rule") {
                                            "rule"
                                        } else {
                                            "doc"
                                        };
                                        self.emit_sync(ProjectSyncChange {
                                            kind: sync_kind,
                                            op: "update",
                                            album_id: Some(album_id.clone()),
                                            doc_id: Some(eid.to_string()),
                                            summary: format!("修改文档「{name}」"),
                                            ..Default::default()
                                        });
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
                            let sync_kind = if doc["docType"].as_str() == Some("rule") {
                                "rule"
                            } else {
                                "doc"
                            };
                            self.emit_sync(ProjectSyncChange {
                                kind: sync_kind,
                                op: "create",
                                album_id: Some(album_id.clone()),
                                doc_id: doc["id"].as_str().map(str::to_string),
                                summary: format!("新建文档「{name}」"),
                                ..Default::default()
                            });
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
                    if let Some(ref existing) = before_doc {
                        if let Err(msg) = ensure_album(existing["albumId"].as_str().unwrap_or("")) {
                            return Ok(ToolResult::error(msg));
                        }
                    } else if bound_project_id.is_some() {
                        return Ok(ToolResult::error("文档不存在"));
                    }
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
                            let sync_kind = if before_doc
                                .as_ref()
                                .and_then(|d| d["docType"].as_str())
                                == Some("rule")
                            {
                                "rule"
                            } else {
                                "doc"
                            };
                            let label_name = before_doc
                                .as_ref()
                                .and_then(|d| d["name"].as_str())
                                .unwrap_or(&doc_id);
                            self.emit_sync(ProjectSyncChange {
                                kind: sync_kind,
                                op: "delete",
                                album_id: before_doc
                                    .as_ref()
                                    .and_then(|d| d["albumId"].as_str())
                                    .map(str::to_string),
                                doc_id: Some(doc_id.clone()),
                                summary: format!("删除文档「{label_name}」"),
                                ..Default::default()
                            });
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
                    if let Err(msg) = ensure_album(&album_id) {
                        return Ok(ToolResult::error(msg));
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "artwork",
                                op: "archive",
                                album_id: Some(album_id.clone()),
                                artwork_id: item["id"].as_str().map(str::to_string),
                                summary: format!(
                                    "归档图片「{}」",
                                    item["name"].as_str().unwrap_or("图片")
                                ),
                                ..Default::default()
                            });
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
                    if let Err(msg) = ensure_album(&target) {
                        return Ok(ToolResult::error(msg));
                    }
                    let prev_item = self.gallery.get_item(&artwork_id, false).ok().flatten();
                    if let Some(ref prev) = prev_item {
                        if let Err(msg) = ensure_album(prev["albumId"].as_str().unwrap_or("")) {
                            return Ok(ToolResult::error(msg));
                        }
                    } else if bound_project_id.is_some() {
                        return Ok(ToolResult::error("作品不存在"));
                    }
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "artwork",
                                op: "move",
                                album_id: Some(target.clone()),
                                artwork_id: Some(artwork_id.clone()),
                                summary: "移动图片".into(),
                                ..Default::default()
                            });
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
                    let prev_item = self.gallery.get_item(&artwork_id, false).ok().flatten();
                    if let Some(ref prev) = prev_item {
                        if let Err(msg) = ensure_album(prev["albumId"].as_str().unwrap_or("")) {
                            return Ok(ToolResult::error(msg));
                        }
                    } else if bound_project_id.is_some() {
                        return Ok(ToolResult::error("作品不存在"));
                    }
                    let prev_name = prev_item
                        .as_ref()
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "artwork",
                                op: "rename",
                                album_id: item["albumId"].as_str().map(str::to_string),
                                artwork_id: Some(artwork_id.clone()),
                                summary: format!("重命名图片为「{name}」"),
                                ..Default::default()
                            });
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
                    if let Err(msg) = ensure_album(&album_id) {
                        return Ok(ToolResult::error(msg));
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
                            self.emit_sync(ProjectSyncChange {
                                kind: "artwork",
                                op: "reorder",
                                album_id: Some(album_id.clone()),
                                summary: format!("调整目录内 {} 张图片顺序", items.len()),
                                ..Default::default()
                            });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::agent::ai::agent::core::context::ToolUseContext;
    use crate::contexts::agent::ai::agent::types::{AgentId, MessageId};
    use crate::contexts::gallery::projectors::GalleryProjector;
    use crate::contexts::generation::accounts::AccountStore;
    use crate::contexts::generation::nai_client::{NaiGateway, TokenVault};
    use crate::contexts::settings::application::SettingsService;
    use crate::kernel::blobs::BlobStore;
    use crate::kernel::bus::Kernel;
    use crate::kernel::logger::AppLogger;
    use crate::kernel::store::EventStore;

    fn make_tool() -> (tempfile::TempDir, Arc<GalleryService>, GalleryProjectTool) {
        let dir = tempfile::tempdir().unwrap();
        let store = EventStore::open(&dir.path().join("test.db")).unwrap();
        let blobs = BlobStore::open(dir.path()).unwrap();
        let kernel = Arc::new(Kernel::new(store, blobs, vec![Box::new(GalleryProjector)]));
        let gallery = Arc::new(GalleryService::new(kernel.clone()));
        let settings = Arc::new(SettingsService::new(kernel.clone()));
        let vault = Arc::new(TokenVault::new(dir.path().join("token.txt")));
        let accounts = Arc::new(AccountStore::new(dir.path().join("accounts.json"), vault.clone()));
        let logger = AppLogger::new(false);
        let gateway = Arc::new(NaiGateway::new(vault.clone()));
        let generation = Arc::new(GenerationService::new(
            kernel,
            gallery.clone(),
            gateway,
            vault,
            accounts,
            settings,
            logger,
        ));
        let tool = GalleryProjectTool::new(gallery.clone(), generation, None);
        (dir, gallery, tool)
    }

    async fn call_tool(
        tool: &GalleryProjectTool,
        ctx: &ToolUseContext,
        input: Value,
    ) -> ToolResult {
        tool.execute(ToolInvocation {
            id: MessageId("test".into()),
            input,
            context: ctx,
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn bound_project_restricts_gallery_project_actions() {
        let (_dir, gallery, tool) = make_tool();
        let p1 = gallery
            .create_comic_project("项目A", "", "rtl", true)
            .unwrap();
        let p1_id = p1["album"]["id"].as_str().unwrap().to_string();
        let p1_scripts = p1["folders"]["scripts"]["id"].as_str().unwrap().to_string();

        let p2 = gallery
            .create_comic_project("项目B", "", "rtl", true)
            .unwrap();
        let p2_id = p2["album"]["id"].as_str().unwrap().to_string();
        let p2_scripts = p2["folders"]["scripts"]["id"].as_str().unwrap().to_string();
        let p2_doc = gallery
            .create_doc(&p2_scripts, "外部脚本.md", "script", "secret")
            .unwrap();
        let p2_doc_id = p2_doc["id"].as_str().unwrap().to_string();

        let ctx_bound = ToolUseContext::builder(AgentId::new(), std::path::PathBuf::from("."))
            .project_id(&p1_id)
            .build()
            .0;

        // 1. get_tree 不传参时自动收口到绑定项目 p1
        let tree = call_tool(&tool, &ctx_bound, json!({ "action": "get_tree" })).await;
        assert!(!tree.is_error);
        assert_eq!(tree.content["id"].as_str(), Some(p1_id.as_str()));

        // 2. get_tree 越界查 p2 被拒
        let tree_p2 = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "get_tree", "project_id": p2_id }),
        )
        .await;
        assert!(tree_p2.is_error);

        // 3. create_project 在绑定状态下被拒
        let create_p = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "create_project", "name": "项目C" }),
        )
        .await;
        assert!(create_p.is_error);

        // 4. create_folder 省略 parent_id 自动挂到 p1 下
        let folder = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "create_folder", "name": "第02话" }),
        )
        .await;
        assert!(!folder.is_error);
        assert_eq!(
            folder.content["album"]["parentId"].as_str(),
            Some(p1_id.as_str())
        );

        // 5. 跨项目读/写/删文档被拒，项目内读写放行
        let read_p2 = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "read_doc", "doc_id": p2_doc_id }),
        )
        .await;
        assert!(read_p2.is_error);

        let write_p2 = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "write_doc", "album_id": p2_scripts, "name": "越界.md", "content": "x" }),
        )
        .await;
        assert!(write_p2.is_error);

        let write_p1 = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "write_doc", "album_id": p1_scripts, "name": "第01话.md", "content": "ok" }),
        )
        .await;
        assert!(!write_p1.is_error);

        // 6. 禁止删除或移动绑定项目根目录本身
        let del_root = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "delete_folder", "album_id": p1_id }),
        )
        .await;
        assert!(del_root.is_error);

        let move_root = call_tool(
            &tool,
            &ctx_bound,
            json!({ "action": "move_folder", "album_id": p1_id, "parent_id": "" }),
        )
        .await;
        assert!(move_root.is_error);
    }
}
