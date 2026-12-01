//! 工作台轮次变更记录器与回滚 / 重放引擎。
//!
//! 将 Agent 对工作台（图库项目/目录、项目文档、归档图片、画师串篮子、生图室表单）的
//! 写入操作按 `(session_id, user_message_id)` 归档到 `agent.sqlite`，在撤回消息时
//! 支持按逆序精确回滚，并在恢复撤回前快照时支持按正序重放。

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{json, Value};

use super::ai::agent::core::context::ToolUseContext;
use super::storage::AgentStore;
use super::types::TurnWorkbenchOp;
use crate::contexts::gallery::application::GalleryService;

/// 轻量变更记录器，注入到各可写工具中。
#[derive(Clone)]
pub struct TurnOpRecorder {
    store: Arc<AgentStore>,
}

impl TurnOpRecorder {
    pub fn new(store: Arc<AgentStore>) -> Self {
        Self { store }
    }

    /// 绑定当前工具调用所属的 `(rollback_session_id, rollback_request_id)` 并写入一条变更记录。
    /// 若调用未绑定会话/消息（如独立测试），则静默忽略。
    pub fn record_ctx(
        &self,
        ctx: &ToolUseContext,
        tool_name: &str,
        op_kind: &str,
        summary: impl AsRef<str>,
        before: Option<&Value>,
        after: Option<&Value>,
    ) {
        let Some(sid) = ctx.owner_session_id() else {
            return;
        };
        let Some(mid) = ctx.owner_request_id() else {
            return;
        };
        let _ = self.store.record_turn_op(
            sid,
            mid,
            tool_name,
            op_kind,
            summary.as_ref(),
            before,
            after,
        );
    }
}

#[derive(Debug, Default)]
pub struct RollbackOutcome {
    pub applied: usize,
    pub warnings: Vec<String>,
    pub studio_restore: Option<Value>,
    pub sync_gallery: bool,
    pub sync_basket: bool,
}

/// 递归捕获一个目录及其所有子目录、文档和归档图片的完整元数据，用于 `delete_folder` 前留底。
pub fn capture_album_subtree(gallery: &GalleryService, root_album_id: &str) -> Option<Value> {
    let all_albums = gallery.list_albums(false).ok()?;
    let root = all_albums
        .iter()
        .find(|a| a["id"].as_str() == Some(root_album_id))?
        .clone();

    // 按广度优先顺序收集整棵子树（保证父目录排在子目录前面，恢复时可直接按序创建）
    let mut ordered_albums: Vec<Value> = vec![root];
    let mut cursor = 0usize;
    while cursor < ordered_albums.len() {
        let pid = ordered_albums[cursor]["id"]
            .as_str()
            .unwrap_or("")
            .to_string();
        for a in &all_albums {
            if a["parentId"].as_str() == Some(pid.as_str()) {
                ordered_albums.push(a.clone());
            }
        }
        cursor += 1;
    }

    let mut docs: Vec<Value> = Vec::new();
    let mut artworks: Vec<Value> = Vec::new();
    for a in &ordered_albums {
        let aid = a["id"].as_str().unwrap_or("");
        if let Ok(list) = gallery.list_docs(aid) {
            docs.extend(list);
        }
        if let Ok(list) = gallery.list_items(aid, false, None, 0, "manual") {
            artworks.extend(list);
        }
    }

    Some(json!({
        "albums": ordered_albums,
        "docs": docs,
        "artworks": artworks,
    }))
}

fn restore_album_subtree(gallery: &GalleryService, snapshot: &Value) -> Result<(), String> {
    let albums = snapshot
        .get("albums")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for a in &albums {
        let id = a["id"].as_str().unwrap_or("");
        let name = a["name"].as_str().unwrap_or("未命名目录");
        let parent_id = a["parentId"].as_str().unwrap_or("");
        let kind = a["albumKind"].as_str().unwrap_or("folder");
        let meta = a.get("meta").cloned().unwrap_or_else(|| json!({}));
        // 若目录已存在则跳过
        if let Ok(Some(existing)) = gallery.get_album(id) {
            if !existing["deleted"].as_bool().unwrap_or(false) {
                continue;
            }
        }
        gallery
            .create_album_ex(name, parent_id, kind, meta, Some(id), false, false)
            .map_err(|e| format!("重建目录「{name}」失败：{}", e.message))?;
    }
    if let Some(docs) = snapshot.get("docs").and_then(Value::as_array) {
        for d in docs {
            let aid = d["albumId"].as_str().unwrap_or("");
            let name = d["name"].as_str().unwrap_or("未命名文档");
            let doc_type = d["docType"].as_str().unwrap_or("note");
            let content = d["content"].as_str().unwrap_or("");
            let _ = gallery.create_doc(aid, name, doc_type, content);
        }
    }
    if let Some(artworks) = snapshot.get("artworks").and_then(Value::as_array) {
        for it in artworks {
            let aid = it["albumId"].as_str().unwrap_or("");
            let hash = it["hash"].as_str().unwrap_or("");
            let name = it["name"].as_str();
            if aid.is_empty() || hash.is_empty() {
                continue;
            }
            let meta_override = json!({
                "artists": it.get("artists").cloned().unwrap_or_else(|| json!([])),
                "artistLine": it.get("artistLine").cloned().unwrap_or_else(|| json!("")),
                "params": it.get("params").cloned().unwrap_or_else(|| json!({})),
                "width": it.get("width").cloned().unwrap_or(Value::Null),
                "height": it.get("height").cloned().unwrap_or(Value::Null),
            });
            let _ = gallery.import_existing_blob(aid, hash, name, Some(meta_override));
        }
    }
    Ok(())
}

fn apply_basket_state(gallery: &GalleryService, state: &Value) -> Result<(), String> {
    let names: Vec<Value> = state
        .get("artists")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    a.get("name")
                        .and_then(Value::as_str)
                        .or_else(|| a.as_str())
                        .map(|s| json!(s))
                })
                .collect()
        })
        .unwrap_or_default();
    gallery
        .basket_clear()
        .map_err(|e| format!("清空画师串篮子失败：{}", e.message))?;
    if !names.is_empty() {
        gallery
            .basket_add(&Value::Array(names))
            .map_err(|e| format!("恢复画师串篮子失败：{}", e.message))?;
    }
    Ok(())
}

/// 按逆序回滚一组工作台变更记录。
pub fn rollback_ops(gallery: &GalleryService, ops: &[TurnWorkbenchOp]) -> RollbackOutcome {
    let mut out = RollbackOutcome::default();
    // 同一轮可能连续多次修改生图室，逆序遍历最后覆盖得到的即为最早一次修改前的状态
    let mut deleted_albums: HashSet<String> = HashSet::new();

    for op in ops.iter().rev() {
        let res: Result<(), String> = match op.op_kind.as_str() {
            "album_create" => {
                out.sync_gallery = true;
                let mut err = None;
                let ids: Vec<String> = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v.get("albumIds"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                // 逆序删除（先子后父，若父目录已整棵删掉则忽略不存在）
                for aid in ids.iter().rev() {
                    if deleted_albums.contains(aid) {
                        continue;
                    }
                    if let Ok(Some(existing)) = gallery.get_album(aid) {
                        if !existing["deleted"].as_bool().unwrap_or(false) {
                            if let Err(e) = gallery.delete_album(aid) {
                                err = Some(format!("撤销新建目录失败：{}", e.message));
                            } else {
                                deleted_albums.insert(aid.clone());
                            }
                        }
                    }
                }
                err.map(Err).unwrap_or(Ok(()))
            }
            "album_rename" => {
                out.sync_gallery = true;
                let aid = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                let prev_name = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["name"].as_str())
                    .unwrap_or("");
                if aid.is_empty() || prev_name.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .rename_album(aid, prev_name)
                        .map(|_| ())
                        .map_err(|e| format!("还原目录名失败：{}", e.message))
                }
            }
            "album_move" => {
                out.sync_gallery = true;
                let aid = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                let prev_parent = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["parentId"].as_str())
                    .unwrap_or("");
                if aid.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .move_album(aid, prev_parent, None)
                        .map(|_| ())
                        .map_err(|e| format!("还原目录位置失败：{}", e.message))
                }
            }
            "album_delete" => {
                out.sync_gallery = true;
                if let Some(before) = op.before_json.as_ref() {
                    restore_album_subtree(gallery, before)
                } else {
                    Ok(())
                }
            }
            "doc_create" => {
                out.sync_gallery = true;
                let did = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["docId"].as_str())
                    .unwrap_or("");
                if did.is_empty() {
                    Ok(())
                } else if gallery.get_doc(did).ok().flatten().is_some() {
                    gallery
                        .delete_doc(did)
                        .map_err(|e| format!("撤销新建文档失败：{}", e.message))
                } else {
                    Ok(())
                }
            }
            "doc_update" => {
                out.sync_gallery = true;
                if let Some(b) = op.before_json.as_ref() {
                    let did = b["docId"].as_str().unwrap_or("");
                    let name = b["name"].as_str();
                    let doc_type = b["docType"].as_str();
                    let content = b["content"].as_str();
                    if did.is_empty() {
                        Ok(())
                    } else {
                        gallery
                            .update_doc(did, name, doc_type, content)
                            .map(|_| ())
                            .map_err(|e| format!("还原文档内容失败：{}", e.message))
                    }
                } else {
                    Ok(())
                }
            }
            "doc_delete" => {
                out.sync_gallery = true;
                if let Some(b) = op.before_json.as_ref() {
                    let aid = b["albumId"].as_str().unwrap_or("");
                    let name = b["name"].as_str().unwrap_or("已恢复文档");
                    let doc_type = b["docType"].as_str().unwrap_or("note");
                    let content = b["content"].as_str().unwrap_or("");
                    if aid.is_empty() {
                        Ok(())
                    } else {
                        gallery
                            .create_doc(aid, name, doc_type, content)
                            .map(|_| ())
                            .map_err(|e| format!("恢复已删文档失败：{}", e.message))
                    }
                } else {
                    Ok(())
                }
            }
            "artwork_create" => {
                out.sync_gallery = true;
                let id = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["artworkId"].as_str())
                    .unwrap_or("");
                if id.is_empty() {
                    Ok(())
                } else if gallery.get_item(id, false).ok().flatten().is_some() {
                    gallery
                        .delete_item(id)
                        .map_err(|e| format!("撤销归档图片失败：{}", e.message))
                } else {
                    Ok(())
                }
            }
            "artwork_move" => {
                out.sync_gallery = true;
                let id = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["artworkId"].as_str())
                    .unwrap_or("");
                let prev_album = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                if id.is_empty() || prev_album.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .move_item(id, prev_album)
                        .map(|_| ())
                        .map_err(|e| format!("还原图片目录失败：{}", e.message))
                }
            }
            "artwork_rename" => {
                out.sync_gallery = true;
                let id = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["artworkId"].as_str())
                    .unwrap_or("");
                let prev_name = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["name"].as_str())
                    .unwrap_or("");
                if id.is_empty() || prev_name.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .rename_item(id, prev_name)
                        .map(|_| ())
                        .map_err(|e| format!("还原图片名称失败：{}", e.message))
                }
            }
            "artwork_reorder" => {
                out.sync_gallery = true;
                let aid = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                let ids: Vec<String> = op
                    .before_json
                    .as_ref()
                    .and_then(|v| v["orderedIds"].as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if aid.is_empty() || ids.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .reorder_items(aid, &ids)
                        .map(|_| ())
                        .map_err(|e| format!("还原页面排序失败：{}", e.message))
                }
            }
            "basket_change" => {
                out.sync_basket = true;
                if let Some(b) = op.before_json.as_ref() {
                    apply_basket_state(gallery, b)
                } else {
                    Ok(())
                }
            }
            "studio_update" => {
                if let Some(b) = op.before_json.as_ref() {
                    out.studio_restore = Some(b.clone());
                }
                Ok(())
            }
            _ => Ok(()),
        };
        match res {
            Ok(()) => out.applied += 1,
            Err(w) => out.warnings.push(w),
        }
    }
    out
}

/// 恢复快照时按正序重放工作台改动（用于恢复被撤回并回滚过的快照）。
pub fn replay_ops(gallery: &GalleryService, ops: &[TurnWorkbenchOp]) -> RollbackOutcome {
    let mut out = RollbackOutcome::default();
    for op in ops {
        let res: Result<(), String> = match op.op_kind.as_str() {
            "album_create" => {
                out.sync_gallery = true;
                if let Some(after) = op.after_json.as_ref() {
                    restore_album_subtree(gallery, after)
                } else {
                    Ok(())
                }
            }
            "album_rename" => {
                out.sync_gallery = true;
                let aid = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                let name = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["name"].as_str())
                    .unwrap_or("");
                if aid.is_empty() || name.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .rename_album(aid, name)
                        .map(|_| ())
                        .map_err(|e| format!("重放目录重命名失败：{}", e.message))
                }
            }
            "album_move" => {
                out.sync_gallery = true;
                let aid = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                let parent = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["parentId"].as_str())
                    .unwrap_or("");
                if aid.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .move_album(aid, parent, None)
                        .map(|_| ())
                        .map_err(|e| format!("重放目录移动失败：{}", e.message))
                }
            }
            "album_delete" => {
                out.sync_gallery = true;
                let aid = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                if aid.is_empty() {
                    Ok(())
                } else if gallery
                    .get_album(aid)
                    .ok()
                    .flatten()
                    .is_some_and(|a| !a["deleted"].as_bool().unwrap_or(false))
                {
                    gallery
                        .delete_album(aid)
                        .map_err(|e| format!("重放目录删除失败：{}", e.message))
                } else {
                    Ok(())
                }
            }
            "doc_create" => {
                out.sync_gallery = true;
                if let Some(a) = op.after_json.as_ref() {
                    let aid = a["albumId"].as_str().unwrap_or("");
                    let name = a["name"].as_str().unwrap_or("未命名文档");
                    let doc_type = a["docType"].as_str().unwrap_or("note");
                    let content = a["content"].as_str().unwrap_or("");
                    if aid.is_empty() {
                        Ok(())
                    } else {
                        gallery
                            .create_doc(aid, name, doc_type, content)
                            .map(|_| ())
                            .map_err(|e| format!("重放新建文档失败：{}", e.message))
                    }
                } else {
                    Ok(())
                }
            }
            "doc_update" => {
                out.sync_gallery = true;
                if let Some(a) = op.after_json.as_ref() {
                    let did = a["docId"].as_str().unwrap_or("");
                    let name = a["name"].as_str();
                    let doc_type = a["docType"].as_str();
                    let content = a["content"].as_str();
                    if did.is_empty() {
                        Ok(())
                    } else {
                        gallery
                            .update_doc(did, name, doc_type, content)
                            .map(|_| ())
                            .map_err(|e| format!("重放文档更新失败：{}", e.message))
                    }
                } else {
                    Ok(())
                }
            }
            "doc_delete" => {
                out.sync_gallery = true;
                let did = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["docId"].as_str())
                    .unwrap_or("");
                if did.is_empty() {
                    Ok(())
                } else if gallery.get_doc(did).ok().flatten().is_some() {
                    gallery
                        .delete_doc(did)
                        .map_err(|e| format!("重放删除文档失败：{}", e.message))
                } else {
                    Ok(())
                }
            }
            "artwork_create" => {
                out.sync_gallery = true;
                if let Some(a) = op.after_json.as_ref() {
                    let aid = a["albumId"].as_str().unwrap_or("");
                    let hash = a["blobHash"].as_str().unwrap_or("");
                    let name = a["name"].as_str();
                    if aid.is_empty() || hash.is_empty() {
                        Ok(())
                    } else {
                        gallery
                            .import_existing_blob(aid, hash, name, None)
                            .map(|_| ())
                            .map_err(|e| format!("重放归档图片失败：{}", e.message))
                    }
                } else {
                    Ok(())
                }
            }
            "artwork_move" => {
                out.sync_gallery = true;
                let id = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["artworkId"].as_str())
                    .unwrap_or("");
                let target = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                if id.is_empty() || target.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .move_item(id, target)
                        .map(|_| ())
                        .map_err(|e| format!("重放图片移动失败：{}", e.message))
                }
            }
            "artwork_rename" => {
                out.sync_gallery = true;
                let id = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["artworkId"].as_str())
                    .unwrap_or("");
                let name = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["name"].as_str())
                    .unwrap_or("");
                if id.is_empty() || name.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .rename_item(id, name)
                        .map(|_| ())
                        .map_err(|e| format!("重放图片重命名失败：{}", e.message))
                }
            }
            "artwork_reorder" => {
                out.sync_gallery = true;
                let aid = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["albumId"].as_str())
                    .unwrap_or("");
                let ids: Vec<String> = op
                    .after_json
                    .as_ref()
                    .and_then(|v| v["orderedIds"].as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if aid.is_empty() || ids.is_empty() {
                    Ok(())
                } else {
                    gallery
                        .reorder_items(aid, &ids)
                        .map(|_| ())
                        .map_err(|e| format!("重放页面排序失败：{}", e.message))
                }
            }
            "basket_change" => {
                out.sync_basket = true;
                if let Some(a) = op.after_json.as_ref() {
                    apply_basket_state(gallery, a)
                } else {
                    Ok(())
                }
            }
            "studio_update" => {
                if let Some(a) = op.after_json.as_ref() {
                    out.studio_restore = Some(a.clone());
                }
                Ok(())
            }
            _ => Ok(()),
        };
        match res {
            Ok(()) => out.applied += 1,
            Err(w) => out.warnings.push(w),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::gallery::projectors::GalleryProjector;
    use crate::kernel::blobs::BlobStore;
    use crate::kernel::bus::Kernel;
    use crate::kernel::store::EventStore;

    fn test_gallery() -> (tempfile::TempDir, GalleryService) {
        let dir = tempfile::tempdir().unwrap();
        let store = EventStore::open(&dir.path().join("test.db")).unwrap();
        let blobs = BlobStore::open(dir.path()).unwrap();
        let kernel = Arc::new(Kernel::new(store, blobs, vec![Box::new(GalleryProjector)]));
        let svc = GalleryService::new(kernel);
        let _ = svc.create_album("默认收藏夹", None, false, false);
        (dir, svc)
    }

    fn make_op(op_kind: &str, before: Option<Value>, after: Option<Value>) -> TurnWorkbenchOp {
        TurnWorkbenchOp {
            id: "op1".into(),
            session_id: "s1".into(),
            message_id: "m1".into(),
            seq: 1,
            tool_name: "GalleryProject".into(),
            op_kind: op_kind.into(),
            summary: op_kind.into(),
            before_json: before,
            after_json: after,
            created_at: 1,
        }
    }

    #[test]
    fn rollback_doc_update_and_basket_change() {
        let (_dir, gallery) = test_gallery();
        let folder = gallery.create_album("测试项目", None, false, false).unwrap();
        let fid = folder["id"].as_str().unwrap();
        let doc = gallery
            .create_doc(fid, "角色设定", "character", "旧设定")
            .unwrap();
        let did = doc["id"].as_str().unwrap();
        gallery
            .update_doc(did, Some("角色设定v2"), Some("character"), Some("新设定"))
            .unwrap();

        let prev_basket = gallery.basket().unwrap();
        gallery.basket_add(&json!(["ciloranko"])).unwrap();
        let next_basket = gallery.basket().unwrap();
        assert_eq!(next_basket.len(), 1);

        let ops = vec![
            make_op(
                "doc_update",
                Some(json!({
                    "docId": did,
                    "name": "角色设定",
                    "docType": "character",
                    "content": "旧设定"
                })),
                Some(json!({
                    "docId": did,
                    "name": "角色设定v2",
                    "docType": "character",
                    "content": "新设定"
                })),
            ),
            make_op(
                "basket_change",
                Some(json!({ "artists": prev_basket })),
                Some(json!({ "artists": next_basket })),
            ),
        ];

        let outcome = rollback_ops(&gallery, &ops);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_eq!(outcome.applied, 2);
        assert!(outcome.sync_gallery);
        assert!(outcome.sync_basket);

        let restored_doc = gallery.get_doc(did).unwrap().unwrap();
        assert_eq!(restored_doc["name"].as_str(), Some("角色设定"));
        assert_eq!(restored_doc["content"].as_str(), Some("旧设定"));
        assert!(gallery.basket().unwrap().is_empty());

        let replay = replay_ops(&gallery, &ops);
        assert!(replay.warnings.is_empty(), "{:?}", replay.warnings);
        let replayed_doc = gallery.get_doc(did).unwrap().unwrap();
        assert_eq!(replayed_doc["content"].as_str(), Some("新设定"));
        assert_eq!(gallery.basket().unwrap().len(), 1);
    }
}
