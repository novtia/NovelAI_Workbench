//! Agent 与漫画项目数据运行态双向同步中枢。
//!
//! 职责：
//! 1. **Agent → 前端**：Agent 工具（`GalleryProject` / `NovelAI` / `ComicTypeset` / `ImageOverlay`）
//!    及撤回/快照恢复对图库项目做出写入时，广播标准化的 `agent://project-sync` 事件，
//!    驱动前端精准刷新 React Query 缓存、无感更新或冲突提示当前打开的文档编辑器。
//! 2. **用户图库操作 → Agent**：用户在图库 UI 中修改项目目录、文档、规则或图片时，
//!    记录到环形变更日志并广播事件；当绑定该项目的 Agent 会话进入下一轮对话时，
//!    按会话水位线提取用户增量变更并格式化为 `<project_sync_delta>` 注入提示词。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::storage::now_ms;
use crate::contexts::gallery::application::GalleryService;

pub const PROJECT_SYNC_EVENT: &str = "agent://project-sync";
const MAX_RING_EVENTS: usize = 256;
const MAX_DELTAS_PER_TURN: usize = 20;

pub type ProjectSyncEmitter = Arc<dyn Fn(&ProjectSyncEvent) + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSyncEvent {
    pub rev: u64,
    /// 变更来源：`"agent"` | `"user"` | `"rollback"`
    pub source: String,
    /// 实体类别：`"album"` | `"doc"` | `"rule"` | `"artwork"`
    pub kind: String,
    /// 操作类型：`"create"` | `"update"` | `"delete"` | `"move"` | `"rename"` | `"reorder"` | `"archive"` | `"meta"`
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_kind: Option<String>,
    pub summary: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectSyncChange {
    pub kind: &'static str,
    pub op: &'static str,
    pub project_id: Option<String>,
    pub album_id: Option<String>,
    pub doc_id: Option<String>,
    pub artwork_id: Option<String>,
    pub album_kind: Option<String>,
    pub summary: String,
}

pub struct ProjectSyncHub {
    gallery: Arc<GalleryService>,
    emitter: Option<ProjectSyncEmitter>,
    next_rev: AtomicU64,
    ring: Mutex<VecDeque<ProjectSyncEvent>>,
    /// `(session_id, project_id) -> last_seen_rev`
    watermarks: Mutex<HashMap<(String, String), u64>>,
}

impl ProjectSyncHub {
    pub fn new(gallery: Arc<GalleryService>, emitter: Option<ProjectSyncEmitter>) -> Self {
        Self {
            gallery,
            emitter,
            next_rev: AtomicU64::new(1),
            ring: Mutex::new(VecDeque::with_capacity(MAX_RING_EVENTS)),
            watermarks: Mutex::new(HashMap::new()),
        }
    }

    pub fn current_rev(&self) -> u64 {
        self.next_rev.load(Ordering::SeqCst).saturating_sub(1)
    }

    pub fn emit_agent_change(&self, change: ProjectSyncChange) -> ProjectSyncEvent {
        self.record_and_emit("agent", change)
    }

    pub fn emit_rollback_change(&self, change: ProjectSyncChange) -> ProjectSyncEvent {
        self.record_and_emit("rollback", change)
    }

    pub fn record_user_change(&self, change: ProjectSyncChange) -> ProjectSyncEvent {
        self.record_and_emit("user", change)
    }

    fn record_and_emit(&self, source: &str, change: ProjectSyncChange) -> ProjectSyncEvent {
        let rev = self.next_rev.fetch_add(1, Ordering::SeqCst);
        let resolved_project_id = change.project_id.or_else(|| {
            change
                .album_id
                .as_deref()
                .and_then(|aid| self.gallery.find_owning_comic_project_id(aid).ok().flatten())
        });
        let evt = ProjectSyncEvent {
            rev,
            source: source.to_string(),
            kind: change.kind.to_string(),
            op: change.op.to_string(),
            project_id: resolved_project_id,
            album_id: change.album_id,
            doc_id: change.doc_id,
            artwork_id: change.artwork_id,
            album_kind: change.album_kind,
            summary: change.summary,
            timestamp: now_ms(),
        };
        if let Ok(mut g) = self.ring.lock() {
            if g.len() >= MAX_RING_EVENTS {
                g.pop_front();
            }
            g.push_back(evt.clone());
        }
        if let Some(emit) = &self.emitter {
            emit(&evt);
        }
        evt
    }

    /// 获取某会话自上次对话以来，用户在指定漫画项目下产生的增量变更，并推进该会话水位线。
    ///
    /// - 首次调用（尚无水位线）时：初始化水位线为当前 `rev` 并返回空（因为首轮系统提示词已包含完整最新目录树与规则）。
    /// - 后续轮次调用时：仅返回 `source == "user"` 且 `project_id == Some(project_id)` 且 `rev > last_seen` 的变更。
    pub fn take_user_deltas_for_session(
        &self,
        session_id: &str,
        project_id: &str,
    ) -> Vec<ProjectSyncEvent> {
        let sid = session_id.trim();
        let pid = project_id.trim();
        if sid.is_empty() || pid.is_empty() {
            return Vec::new();
        }
        let latest = self.current_rev();
        let key = (sid.to_string(), pid.to_string());
        let prev_rev = {
            let Ok(mut wm) = self.watermarks.lock() else {
                return Vec::new();
            };
            match wm.get(&key).copied() {
                Some(prev) => {
                    wm.insert(key, latest);
                    prev
                }
                None => {
                    wm.insert(key, latest);
                    return Vec::new();
                }
            }
        };
        if latest <= prev_rev {
            return Vec::new();
        }
        let Ok(ring) = self.ring.lock() else {
            return Vec::new();
        };
        let mut out: Vec<ProjectSyncEvent> = ring
            .iter()
            .filter(|e| {
                e.rev > prev_rev
                    && e.source == "user"
                    && e.project_id.as_deref() == Some(pid)
            })
            .cloned()
            .collect();
        if out.len() > MAX_DELTAS_PER_TURN {
            let skip = out.len() - MAX_DELTAS_PER_TURN;
            out.drain(0..skip);
        }
        out
    }
}

/// 将用户自上轮对话以来在图库中的变更格式化为 `<project_sync_delta>` 提示块。
pub fn format_project_sync_delta(deltas: &[ProjectSyncEvent]) -> String {
    if deltas.is_empty() {
        return String::new();
    }
    let mut lines = Vec::with_capacity(deltas.len() + 4);
    lines.push("<project_sync_delta>".to_string());
    lines.push("【项目实时同步提醒】自上一轮对话以来，用户在图库工作台中对当前漫画项目执行了以下更改（系统提示词中的目录树与项目规则已同步为最新状态，请注意避免基于旧记忆覆盖用户刚做的修改）：".to_string());
    for d in deltas {
        let mut refs = Vec::new();
        if let Some(aid) = d.album_id.as_deref().filter(|s| !s.is_empty()) {
            refs.push(format!("album_id: `{aid}`"));
        }
        if let Some(did) = d.doc_id.as_deref().filter(|s| !s.is_empty()) {
            refs.push(format!("doc_id: `{did}`"));
        }
        let ref_suffix = if refs.is_empty() {
            String::new()
        } else {
            format!(" ({})", refs.join(", "))
        };
        lines.push(format!("- [{}/{}] {}{}", d.kind, d.op, d.summary, ref_suffix));
    }
    lines.push("</project_sync_delta>".to_string());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::gallery::projectors::GalleryProjector;
    use crate::kernel::blobs::BlobStore;
    use crate::kernel::bus::Kernel;
    use crate::kernel::store::EventStore;
    use tempfile::tempdir;

    #[test]
    fn project_sync_tracks_user_deltas_per_session_and_resolves_project() {
        let dir = tempdir().unwrap();
        let store = EventStore::open(&dir.path().join("test.db")).unwrap();
        let blobs = BlobStore::open(dir.path()).unwrap();
        let kernel = Arc::new(Kernel::new(store, blobs, vec![Box::new(GalleryProjector)]));
        let gallery = Arc::new(GalleryService::new(kernel));

        let p1 = gallery
            .create_comic_project("漫画A", "", "rtl", true)
            .unwrap();
        let p1_id = p1["album"]["id"].as_str().unwrap().to_string();
        let p1_scripts = p1["folders"]["scripts"]["id"].as_str().unwrap().to_string();

        let p2 = gallery
            .create_comic_project("漫画B", "", "rtl", true)
            .unwrap();
        let p2_id = p2["album"]["id"].as_str().unwrap().to_string();

        let hub = ProjectSyncHub::new(gallery, None);

        // 首轮：初始化水位线，返回空
        assert!(hub.take_user_deltas_for_session("s1", &p1_id).is_empty());

        // Agent 自身变更不应进入 user delta，但应自动推导出 project_id
        let agent_evt = hub.emit_agent_change(ProjectSyncChange {
            kind: "doc",
            op: "update",
            album_id: Some(p1_scripts.clone()),
            doc_id: Some("doc_a".into()),
            summary: "Agent 更新分镜".into(),
            ..Default::default()
        });
        assert_eq!(agent_evt.project_id.as_deref(), Some(p1_id.as_str()));
        assert!(hub.take_user_deltas_for_session("s1", &p1_id).is_empty());

        // 用户修改 p1 规则 + 修改 p2 目录
        hub.record_user_change(ProjectSyncChange {
            kind: "rule",
            op: "update",
            album_id: Some(p1_scripts.clone()),
            doc_id: Some("doc_rule_1".into()),
            summary: "更新项目规则「画风铁律.md」".into(),
            ..Default::default()
        });
        hub.record_user_change(ProjectSyncChange {
            kind: "album",
            op: "rename",
            album_id: Some(p2_id.clone()),
            summary: "重命名漫画B".into(),
            ..Default::default()
        });

        let deltas = hub.take_user_deltas_for_session("s1", &p1_id);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].kind, "rule");
        assert_eq!(deltas[0].doc_id.as_deref(), Some("doc_rule_1"));

        let rendered = format_project_sync_delta(&deltas);
        assert!(rendered.contains("<project_sync_delta>"));
        assert!(rendered.contains("画风铁律.md"));

        // 再次拉取为空（水位线已推进）
        assert!(hub.take_user_deltas_for_session("s1", &p1_id).is_empty());
    }
}
