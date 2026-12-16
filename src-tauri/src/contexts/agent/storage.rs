//! Agent 独立 SQLite 存储层：`agent.sqlite`。
//! 与工作台的 `events.sqlite` 完全隔离，不影响事件哈希链与投影校验。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use super::ai::agent::config::builtin::{normalize_agent_type, AGENT_DEFAULT};
use super::error::{AppError, AppResult};
use super::types::{
    AgentAttachment, AgentDailyUsageStat, AgentMessage, AgentModelUsageStat, AgentSession,
    AgentSessionSummary, AgentSessionUsageStat, AgentSettings, AgentSnapshotRecord,
    AgentSnapshotSummary, AgentUsageStats, AgentUsageTotals, CustomAgent, ModelParamSettings,
    SessionWithMessages, TurnWorkbenchOp, WithdrawChangeSummary, WithdrawPreview,
    DEFAULT_HISTORY_TURNS,
};
use crate::assets;

pub struct AgentStore {
    db_path: PathBuf,
    media_root: PathBuf,
    conn: Mutex<Connection>,
}

const SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS agent_settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_sessions (
    id                  TEXT PRIMARY KEY,
    title               TEXT NOT NULL,
    provider_id         TEXT,
    model               TEXT,
    agent_type          TEXT NOT NULL DEFAULT 'default',
    system_prompt       TEXT NOT NULL DEFAULT '',
    history_turns       INTEGER NOT NULL DEFAULT 12,
    llm_params          TEXT,
    parent_session_id   TEXT REFERENCES agent_sessions(id) ON DELETE CASCADE,
    is_temporary        INTEGER NOT NULL DEFAULT 0,
    context_window      INTEGER,
    context_window_used INTEGER NOT NULL DEFAULT 0,
    last_response_id    TEXT,
    cache_thinking_key  TEXT,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_sessions_updated ON agent_sessions(is_temporary, updated_at DESC);

CREATE TABLE IF NOT EXISTS agent_messages (
    id          TEXT PRIMARY KEY,
    session_id  TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
    role        TEXT NOT NULL,
    text        TEXT,
    params_json TEXT,
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_messages_session ON agent_messages(session_id, created_at ASC);

CREATE TABLE IF NOT EXISTS agent_attachments (
    id          TEXT PRIMARY KEY,
    session_id  TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
    message_id  TEXT REFERENCES agent_messages(id) ON DELETE CASCADE,
    role        TEXT NOT NULL,
    mime        TEXT NOT NULL,
    rel_path    TEXT NOT NULL DEFAULT '',
    blob_hash   TEXT,
    width       INTEGER,
    height      INTEGER,
    bytes       INTEGER NOT NULL DEFAULT 0,
    ord         INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_att_msg ON agent_attachments(message_id, ord);
CREATE INDEX IF NOT EXISTS idx_agent_att_session ON agent_attachments(session_id);

CREATE TABLE IF NOT EXISTS agent_custom_agents (
    agent_type    TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    when_to_use   TEXT NOT NULL DEFAULT '',
    system_prompt TEXT NOT NULL DEFAULT '',
    model         TEXT,
    tools_json    TEXT NOT NULL DEFAULT '[]',
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_turn_ops (
    id          TEXT PRIMARY KEY,
    session_id  TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
    message_id  TEXT NOT NULL,
    seq         INTEGER NOT NULL,
    tool_name   TEXT NOT NULL,
    op_kind     TEXT NOT NULL,
    summary     TEXT NOT NULL,
    before_json TEXT,
    after_json  TEXT,
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_turn_ops_sess_msg
    ON agent_turn_ops(session_id, message_id, seq ASC);

CREATE TABLE IF NOT EXISTS agent_snapshots (
    id                    TEXT PRIMARY KEY,
    session_id            TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
    label                 TEXT NOT NULL,
    trigger_kind          TEXT NOT NULL,
    anchor_message_id     TEXT,
    message_count         INTEGER NOT NULL,
    messages_json         TEXT NOT NULL,
    turn_ops_json         TEXT NOT NULL DEFAULT '[]',
    rolled_back_workbench INTEGER NOT NULL DEFAULT 0,
    studio_state_json     TEXT,
    created_at            INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_snapshots_session
    ON agent_snapshots(session_id, created_at DESC);
"#;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn new_id() -> String {
    ulid::Ulid::new().to_string().to_lowercase()
}

fn attachment_url(session_id: &str, rel_path: &str, blob_hash: Option<&str>) -> String {
    if let Some(h) = blob_hash.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("{}/blobs/{h}", assets::base());
    }
    if !rel_path.trim().is_empty() {
        return format!("{}/agent-media/{session_id}/{rel_path}", assets::base());
    }
    String::new()
}

impl AgentStore {
    pub fn open(data_dir: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(data_dir)?;
        let db_path = data_dir.join("agent.sqlite");
        let media_root = data_dir.join("agent_media");
        std::fs::create_dir_all(&media_root)?;
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            db_path,
            media_root,
            conn: Mutex::new(conn),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn media_root(&self) -> &Path {
        &self.media_root
    }

    fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ─── Settings ──────────────────────────────────────────────────────────

    pub fn get_settings(&self) -> AppResult<AgentSettings> {
        let conn = self.lock_conn();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM agent_settings WHERE key = 'settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(s) => Ok(serde_json::from_str(&s).unwrap_or_default()),
            None => Ok(AgentSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AgentSettings) -> AppResult<AgentSettings> {
        let conn = self.lock_conn();
        let json = serde_json::to_string(settings)?;
        conn.execute(
            "INSERT INTO agent_settings(key, value) VALUES ('settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![json],
        )?;
        Ok(settings.clone())
    }

    // ─── Sessions ──────────────────────────────────────────────────────────

    pub fn list_sessions(&self) -> AppResult<Vec<AgentSessionSummary>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.title, s.provider_id, s.model, s.agent_type, s.updated_at, s.created_at,
                    (SELECT COUNT(*) FROM agent_messages m WHERE m.session_id = s.id) AS msg_count
             FROM agent_sessions s
             WHERE s.is_temporary = 0
             ORDER BY s.updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AgentSessionSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                provider_id: r.get(2)?,
                model: r.get(3)?,
                agent_type: normalize_agent_type(&r.get::<_, String>(4)?).to_string(),
                updated_at: r.get(5)?,
                created_at: r.get(6)?,
                message_count: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_session(
        &self,
        title: Option<&str>,
        provider_id: Option<&str>,
        model: Option<&str>,
        agent_type: Option<&str>,
        parent_session_id: Option<&str>,
        is_temporary: bool,
    ) -> AppResult<AgentSession> {
        let settings = self.get_settings()?;
        let now = now_ms();
        let id = new_id();
        let title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("新对话")
            .to_string();
        let prov = provider_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let d = settings.default_provider_id.trim();
                (!d.is_empty()).then(|| d.to_string())
            });
        let mdl = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let d = settings.default_model.trim();
                (!d.is_empty()).then(|| d.to_string())
            });
        let agent_type = agent_type
            .map(normalize_agent_type)
            .unwrap_or(AGENT_DEFAULT)
            .to_string();
        let llm_params = settings.default_params.clone();
        let llm_params_json = serde_json::to_string(&llm_params)?;

        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO agent_sessions (
                id, title, provider_id, model, agent_type, system_prompt,
                history_turns, llm_params, parent_session_id, is_temporary,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, ?7, ?8, ?9, ?10, ?10)",
            params![
                id,
                title,
                prov,
                mdl,
                agent_type,
                settings.history_turns.max(1),
                llm_params_json,
                parent_session_id,
                if is_temporary { 1 } else { 0 },
                now,
            ],
        )?;
        drop(conn);
        self.get_session(&id)
    }

    pub fn get_session(&self, id: &str) -> AppResult<AgentSession> {
        let conn = self.lock_conn();
        conn.query_row(
            "SELECT id, title, provider_id, model, agent_type, system_prompt,
                    history_turns, llm_params, parent_session_id, is_temporary,
                    context_window, context_window_used, last_response_id, cache_thinking_key,
                    created_at, updated_at
             FROM agent_sessions WHERE id = ?1",
            params![id],
            |r| {
                let params_raw: Option<String> = r.get(7)?;
                let llm_params = params_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<ModelParamSettings>(s).ok())
                    .unwrap_or_default();
                Ok(AgentSession {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    provider_id: r.get(2)?,
                    model: r.get(3)?,
                    agent_type: normalize_agent_type(&r.get::<_, String>(4)?).to_string(),
                    system_prompt: r.get(5)?,
                    history_turns: r.get::<_, i64>(6).unwrap_or(DEFAULT_HISTORY_TURNS),
                    llm_params,
                    parent_session_id: r.get(8)?,
                    is_temporary: r.get::<_, i64>(9)? != 0,
                    context_window: r.get(10)?,
                    context_window_used: r.get(11)?,
                    last_response_id: r.get(12)?,
                    cache_thinking_key: r.get(13)?,
                    created_at: r.get(14)?,
                    updated_at: r.get(15)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("session not found: {id}")))
    }

    pub fn rename_session(&self, id: &str, title: &str) -> AppResult<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(AppError::Invalid("会话标题不能为空".into()));
        }
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE agent_sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now_ms(), id],
        )?;
        Ok(())
    }

    pub fn update_session_model(
        &self,
        id: &str,
        provider_id: Option<&str>,
        model: Option<&str>,
        agent_type: Option<&str>,
        llm_params: Option<&ModelParamSettings>,
    ) -> AppResult<AgentSession> {
        let mut s = self.get_session(id)?;
        if let Some(p) = provider_id {
            s.provider_id = (!p.trim().is_empty()).then(|| p.trim().to_string());
        }
        if let Some(m) = model {
            s.model = (!m.trim().is_empty()).then(|| m.trim().to_string());
        }
        if let Some(a) = agent_type {
            if !a.trim().is_empty() {
                s.agent_type = normalize_agent_type(a).to_string();
            }
        }
        if let Some(lp) = llm_params {
            s.llm_params = lp.clone();
        }
        let params_json = serde_json::to_string(&s.llm_params)?;
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE agent_sessions
             SET provider_id = ?1, model = ?2, agent_type = ?3, llm_params = ?4, updated_at = ?5
             WHERE id = ?6",
            params![s.provider_id, s.model, s.agent_type, params_json, now_ms(), id],
        )?;
        drop(conn);
        self.get_session(id)
    }

    pub fn delete_session(&self, id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM agent_sessions WHERE id = ?1", params![id])?;
        drop(conn);
        let dir = self.media_root.join(id);
        if dir.is_dir() {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(())
    }

    pub fn touch_session(&self, id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE agent_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now_ms(), id],
        )?;
        Ok(())
    }

    // ─── Messages & Attachments ────────────────────────────────────────────

    pub fn insert_message(
        &self,
        session_id: &str,
        role: &str,
        text: Option<&str>,
        params_val: Option<&Value>,
    ) -> AppResult<AgentMessage> {
        let id = new_id();
        let now = now_ms();
        let params_json = params_val.map(|v| v.to_string());
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO agent_messages (id, session_id, role, text, params_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, session_id, role, text, params_json, now],
        )?;
        conn.execute(
            "UPDATE agent_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, session_id],
        )?;
        drop(conn);
        self.get_message(&id)
    }

    pub fn get_message(&self, id: &str) -> AppResult<AgentMessage> {
        let conn = self.lock_conn();
        let mut msg = conn
            .query_row(
                "SELECT id, session_id, role, text, params_json, created_at
                 FROM agent_messages WHERE id = ?1",
                params![id],
                |r| {
                    let raw: Option<String> = r.get(4)?;
                    let params = raw
                        .as_deref()
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .unwrap_or_else(|| serde_json::json!({}));
                    Ok(AgentMessage {
                        id: r.get(0)?,
                        session_id: r.get(1)?,
                        role: r.get(2)?,
                        text: r.get(3)?,
                        params,
                        attachments: Vec::new(),
                        created_at: r.get(5)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("message not found: {id}")))?;
        msg.attachments = Self::list_attachments_for_message_conn(&conn, &msg.id)?;
        Ok(msg)
    }

    pub fn load_session(&self, id: &str) -> AppResult<SessionWithMessages> {
        let session = self.get_session(id)?;
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, role, text, params_json, created_at
             FROM agent_messages WHERE session_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![id], |r| {
            let raw: Option<String> = r.get(4)?;
            let params = raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            Ok(AgentMessage {
                id: r.get(0)?,
                session_id: r.get(1)?,
                role: r.get(2)?,
                text: r.get(3)?,
                params,
                attachments: Vec::new(),
                created_at: r.get(5)?,
            })
        })?;
        let mut messages = Vec::new();
        for row in rows {
            let mut m = row?;
            m.attachments = Self::list_attachments_for_message_conn(&conn, &m.id)?;
            messages.push(m);
        }
        Ok(SessionWithMessages { session, messages })
    }

    pub fn delete_message(&self, id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM agent_messages WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn delete_messages_after(&self, session_id: &str, message_id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        let row: Option<(i64, i64)> = conn
            .query_row(
                "SELECT created_at, rowid FROM agent_messages WHERE id = ?1 AND session_id = ?2",
                params![message_id, session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((ts, rowid)) = row {
            conn.execute(
                "DELETE FROM agent_messages
                 WHERE session_id = ?1
                   AND (created_at > ?2 OR (created_at = ?2 AND rowid > ?3))",
                params![session_id, ts, rowid],
            )?;
        }
        Ok(())
    }

    pub fn update_message_text(&self, id: &str, text: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE agent_messages SET text = ?1 WHERE id = ?2",
            params![text, id],
        )?;
        Ok(())
    }

    pub fn merge_message_param(&self, id: &str, key: &str, val: Value) -> AppResult<()> {
        let conn = self.lock_conn();
        let existing: Option<String> = conn
            .query_row(
                "SELECT params FROM agent_messages WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        let mut obj = existing
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        obj.insert(key.to_string(), val);
        let serialized = serde_json::to_string(&Value::Object(obj))?;
        conn.execute(
            "UPDATE agent_messages SET params = ?1 WHERE id = ?2",
            params![serialized, id],
        )?;
        Ok(())
    }

    /// 撤回指定消息及其之后的所有消息，同时解绑该消息的图片附件（保留文件以便重新放回输入框编辑）。
    pub fn withdraw_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> AppResult<(String, Vec<AgentAttachment>)> {
        let conn = self.lock_conn();
        let row: Option<(Option<String>, i64, i64)> = conn
            .query_row(
                "SELECT text, created_at, rowid FROM agent_messages WHERE id = ?1 AND session_id = ?2",
                params![message_id, session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (text, created_at, rowid) = row
            .ok_or_else(|| AppError::NotFound(format!("message not found: {message_id}")))?;

        let mut attachments = Self::list_attachments_for_message_conn(&conn, message_id)?;
        if !attachments.is_empty() {
            conn.execute(
                "UPDATE agent_attachments SET message_id = NULL WHERE message_id = ?1",
                params![message_id],
            )?;
            for att in &mut attachments {
                att.message_id = None;
            }
        }

        // 同步清理被撤回消息关联的轮次工作台变更记录（撤回前已由快照完整备份）
        conn.execute(
            "DELETE FROM agent_turn_ops
             WHERE session_id = ?1
               AND message_id IN (
                   SELECT id FROM agent_messages
                   WHERE session_id = ?1
                     AND (created_at > ?2 OR (created_at = ?2 AND rowid >= ?3))
               )",
            params![session_id, created_at, rowid],
        )?;
        conn.execute(
            "DELETE FROM agent_messages
             WHERE session_id = ?1
               AND (created_at > ?2 OR (created_at = ?2 AND rowid >= ?3))",
            params![session_id, created_at, rowid],
        )?;
        conn.execute(
            "UPDATE agent_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now_ms(), session_id],
        )?;
        Ok((text.unwrap_or_default(), attachments))
    }

    fn list_attachments_for_message_conn(
        conn: &Connection,
        message_id: &str,
    ) -> AppResult<Vec<AgentAttachment>> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, message_id, role, mime, rel_path, blob_hash,
                    width, height, bytes, ord, created_at
             FROM agent_attachments WHERE message_id = ?1 ORDER BY ord ASC, created_at ASC",
        )?;
        let rows = stmt.query_map(params![message_id], |r| {
            let session_id: String = r.get(1)?;
            let rel_path: String = r.get(5)?;
            let blob_hash: Option<String> = r.get(6)?;
            let url = attachment_url(&session_id, &rel_path, blob_hash.as_deref());
            Ok(AgentAttachment {
                id: r.get(0)?,
                session_id,
                message_id: r.get(2)?,
                role: r.get(3)?,
                mime: r.get(4)?,
                rel_path,
                blob_hash,
                url,
                width: r.get(7)?,
                height: r.get(8)?,
                bytes: r.get(9)?,
                ord: r.get(10)?,
                created_at: r.get(11)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn save_uploaded_attachment(
        &self,
        session_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> AppResult<AgentAttachment> {
        let id = new_id();
        let ext = match mime {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "png",
        };
        let file_name = format!("{id}.{ext}");
        let dir = self.media_root.join(session_id);
        std::fs::create_dir_all(&dir)?;
        let full = dir.join(&file_name);
        std::fs::write(&full, bytes)?;

        let dims = image::load_from_memory(bytes)
            .ok()
            .map(|img| (img.width() as i64, img.height() as i64));
        let now = now_ms();
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO agent_attachments
             (id, session_id, message_id, role, mime, rel_path, blob_hash, width, height, bytes, ord, created_at)
             VALUES (?1, ?2, NULL, 'input', ?3, ?4, NULL, ?5, ?6, ?7, 0, ?8)",
            params![
                id,
                session_id,
                mime,
                file_name,
                dims.map(|d| d.0),
                dims.map(|d| d.1),
                bytes.len() as i64,
                now
            ],
        )?;
        Ok(AgentAttachment {
            id,
            session_id: session_id.to_string(),
            message_id: None,
            role: "input".into(),
            mime: mime.to_string(),
            url: attachment_url(session_id, &file_name, None),
            rel_path: file_name,
            blob_hash: None,
            width: dims.map(|d| d.0),
            height: dims.map(|d| d.1),
            bytes: bytes.len() as i64,
            ord: 0,
            created_at: now,
        })
    }

    pub fn save_blob_attachment(
        &self,
        session_id: &str,
        message_id: Option<&str>,
        role: &str,
        blob_hash: &str,
        mime: &str,
        width: Option<i64>,
        height: Option<i64>,
        bytes: i64,
        ord: i64,
    ) -> AppResult<AgentAttachment> {
        let id = new_id();
        let now = now_ms();
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO agent_attachments
             (id, session_id, message_id, role, mime, rel_path, blob_hash, width, height, bytes, ord, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, ?7, ?8, ?9, ?10, ?11)",
            params![id, session_id, message_id, role, mime, blob_hash, width, height, bytes, ord, now],
        )?;
        Ok(AgentAttachment {
            id,
            session_id: session_id.to_string(),
            message_id: message_id.map(str::to_string),
            role: role.to_string(),
            mime: mime.to_string(),
            rel_path: String::new(),
            blob_hash: Some(blob_hash.to_string()),
            url: attachment_url(session_id, "", Some(blob_hash)),
            width,
            height,
            bytes,
            ord,
            created_at: now,
        })
    }

    pub fn bind_attachments_to_message(
        &self,
        attachment_ids: &[String],
        message_id: &str,
    ) -> AppResult<()> {
        let conn = self.lock_conn();
        for (i, aid) in attachment_ids.iter().enumerate() {
            conn.execute(
                "UPDATE agent_attachments SET message_id = ?1, ord = ?2 WHERE id = ?3",
                params![message_id, i as i64, aid],
            )?;
        }
        Ok(())
    }

    pub fn get_attachment(&self, id: &str) -> AppResult<AgentAttachment> {
        let conn = self.lock_conn();
        conn.query_row(
            "SELECT id, session_id, message_id, role, mime, rel_path, blob_hash,
                    width, height, bytes, ord, created_at
             FROM agent_attachments WHERE id = ?1",
            params![id],
            |r| {
                let session_id: String = r.get(1)?;
                let rel_path: String = r.get(5)?;
                let blob_hash: Option<String> = r.get(6)?;
                let url = attachment_url(&session_id, &rel_path, blob_hash.as_deref());
                Ok(AgentAttachment {
                    id: r.get(0)?,
                    session_id,
                    message_id: r.get(2)?,
                    role: r.get(3)?,
                    mime: r.get(4)?,
                    rel_path,
                    blob_hash,
                    url,
                    width: r.get(7)?,
                    height: r.get(8)?,
                    bytes: r.get(9)?,
                    ord: r.get(10)?,
                    created_at: r.get(11)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("attachment not found: {id}")))
    }

    // ─── Custom Agents ─────────────────────────────────────────────────────

    pub fn list_custom_agents(&self) -> AppResult<Vec<CustomAgent>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT agent_type, name, when_to_use, system_prompt, model, tools_json, created_at, updated_at
             FROM agent_custom_agents ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let tools_raw: String = r.get(5)?;
            let tools: Vec<String> = serde_json::from_str(&tools_raw).unwrap_or_default();
            Ok(CustomAgent {
                agent_type: r.get(0)?,
                name: r.get(1)?,
                when_to_use: r.get(2)?,
                system_prompt: r.get(3)?,
                model: r.get(4)?,
                tools,
                created_at: r.get(6)?,
                updated_at: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn save_custom_agent(
        &self,
        agent_type: Option<&str>,
        name: &str,
        when_to_use: &str,
        system_prompt: &str,
        model: Option<&str>,
        tools: &[String],
    ) -> AppResult<CustomAgent> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::Invalid("子代理名称不能为空".into()));
        }
        let now = now_ms();
        let id = agent_type
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("custom-{}", new_id()));
        let tools_json = serde_json::to_string(tools)?;
        let model = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO agent_custom_agents
             (agent_type, name, when_to_use, system_prompt, model, tools_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT(agent_type) DO UPDATE SET
               name = excluded.name,
               when_to_use = excluded.when_to_use,
               system_prompt = excluded.system_prompt,
               model = excluded.model,
               tools_json = excluded.tools_json,
               updated_at = excluded.updated_at",
            params![id, name, when_to_use, system_prompt, model, tools_json, now],
        )?;
        Ok(CustomAgent {
            agent_type: id,
            name: name.to_string(),
            when_to_use: when_to_use.to_string(),
            system_prompt: system_prompt.to_string(),
            model,
            tools: tools.to_vec(),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn delete_custom_agent(&self, agent_type: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM agent_custom_agents WHERE agent_type = ?1",
            params![agent_type],
        )?;
        Ok(())
    }

    // ─── Usage Stats ───────────────────────────────────────────────────────

    pub fn get_usage_stats(
        &self,
        days: Option<i64>,
        current_session_id: Option<&str>,
    ) -> AppResult<AgentUsageStats> {
        use chrono::{Local, TimeZone};
        use std::collections::{BTreeMap, HashMap};

        let cutoff_ms: Option<i64> = match days {
            Some(d) if d <= 0 => None,
            Some(1) => {
                // 今日 00:00:00（本地时间）
                let today = Local::now().date_naive();
                today
                    .and_hms_opt(0, 0, 0)
                    .and_then(|dt| Local.from_local_datetime(&dt).earliest())
                    .map(|dt| dt.timestamp_millis())
            }
            Some(d) => {
                let start_date = Local::now().date_naive() - chrono::Duration::days(d - 1);
                start_date
                    .and_hms_opt(0, 0, 0)
                    .and_then(|dt| Local.from_local_datetime(&dt).earliest())
                    .map(|dt| dt.timestamp_millis())
            }
            None => None,
        };

        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT m.session_id, COALESCE(s.title, '未命名对话'), m.params_json, m.created_at
             FROM agent_messages m
             LEFT JOIN agent_sessions s ON s.id = m.session_id
             WHERE m.role = 'assistant'
               AND m.params_json IS NOT NULL
               AND (?1 IS NULL OR m.created_at >= ?1)
             ORDER BY m.created_at ASC",
        )?;

        struct ModelAcc {
            model: String,
            provider: String,
            messages: i64,
            prompt_tokens: i64,
            completion_tokens: i64,
            total_tokens: i64,
            cache_read_tokens: i64,
            cache_write_tokens: i64,
            ttft_sum: f64,
            ttft_cnt: i64,
            tps_sum: f64,
            tps_cnt: i64,
        }

        let mut totals = AgentUsageTotals::default();
        let mut total_ttft_sum = 0.0f64;
        let mut total_ttft_cnt = 0i64;
        let mut total_tps_sum = 0.0f64;
        let mut total_tps_cnt = 0i64;

        let mut model_map: HashMap<(String, String), ModelAcc> = HashMap::new();
        let mut day_map: BTreeMap<String, AgentDailyUsageStat> = BTreeMap::new();
        let mut session_map: HashMap<String, AgentSessionUsageStat> = HashMap::new();

        let rows = stmt.query_map(params![cutoff_ms], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;

        for row in rows {
            let (session_id, title, params_raw, created_at) = row?;
            let Ok(params_val) = serde_json::from_str::<Value>(&params_raw) else {
                continue;
            };
            let usage = params_val.get("usage");
            let prompt_tokens = usage
                .and_then(|u| u.get("prompt_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let completion_tokens = usage
                .and_then(|u| u.get("completion_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let raw_total = usage
                .and_then(|u| u.get("total_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let total_tokens = if raw_total > 0 {
                raw_total
            } else {
                prompt_tokens + completion_tokens
            };
            let cache_read_tokens = usage
                .and_then(|u| u.get("cache_read_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let cache_write_tokens = usage
                .and_then(|u| u.get("cache_write_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);

            if prompt_tokens == 0 && completion_tokens == 0 && total_tokens == 0 {
                continue;
            }

            let model = params_val
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未知模型")
                .to_string();
            let provider = params_val
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未知提供商")
                .to_string();

            let timing = params_val.get("timing");
            let ttft_ms = timing
                .and_then(|t| t.get("ttft_ms"))
                .and_then(Value::as_f64)
                .filter(|v| *v >= 0.0);
            let tps = timing
                .and_then(|t| t.get("tps"))
                .and_then(Value::as_f64)
                .filter(|v| *v > 0.0);

            totals.messages += 1;
            totals.prompt_tokens += prompt_tokens;
            totals.completion_tokens += completion_tokens;
            totals.total_tokens += total_tokens;
            totals.cache_read_tokens += cache_read_tokens;
            totals.cache_write_tokens += cache_write_tokens;
            if let Some(v) = ttft_ms {
                total_ttft_sum += v;
                total_ttft_cnt += 1;
            }
            if let Some(v) = tps {
                total_tps_sum += v;
                total_tps_cnt += 1;
            }

            let m_entry = model_map
                .entry((model.clone(), provider.clone()))
                .or_insert_with(|| ModelAcc {
                    model,
                    provider,
                    messages: 0,
                    prompt_tokens: 0,
                    completion_tokens: 0,
                    total_tokens: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    ttft_sum: 0.0,
                    ttft_cnt: 0,
                    tps_sum: 0.0,
                    tps_cnt: 0,
                });
            m_entry.messages += 1;
            m_entry.prompt_tokens += prompt_tokens;
            m_entry.completion_tokens += completion_tokens;
            m_entry.total_tokens += total_tokens;
            m_entry.cache_read_tokens += cache_read_tokens;
            m_entry.cache_write_tokens += cache_write_tokens;
            if let Some(v) = ttft_ms {
                m_entry.ttft_sum += v;
                m_entry.ttft_cnt += 1;
            }
            if let Some(v) = tps {
                m_entry.tps_sum += v;
                m_entry.tps_cnt += 1;
            }

            let date_key = Local
                .timestamp_millis_opt(created_at)
                .single()
                .map(|dt| dt.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let d_entry = day_map
                .entry(date_key.clone())
                .or_insert_with(|| AgentDailyUsageStat {
                    date: date_key,
                    messages: 0,
                    prompt_tokens: 0,
                    completion_tokens: 0,
                    total_tokens: 0,
                    cache_read_tokens: 0,
                });
            d_entry.messages += 1;
            d_entry.prompt_tokens += prompt_tokens;
            d_entry.completion_tokens += completion_tokens;
            d_entry.total_tokens += total_tokens;
            d_entry.cache_read_tokens += cache_read_tokens;

            let s_entry = session_map
                .entry(session_id.clone())
                .or_insert_with(|| AgentSessionUsageStat {
                    session_id,
                    title,
                    messages: 0,
                    prompt_tokens: 0,
                    completion_tokens: 0,
                    total_tokens: 0,
                    cache_read_tokens: 0,
                    last_active_at: created_at,
                });
            s_entry.messages += 1;
            s_entry.prompt_tokens += prompt_tokens;
            s_entry.completion_tokens += completion_tokens;
            s_entry.total_tokens += total_tokens;
            s_entry.cache_read_tokens += cache_read_tokens;
            if created_at > s_entry.last_active_at {
                s_entry.last_active_at = created_at;
            }
        }

        totals.avg_ttft_ms = (total_ttft_cnt > 0)
            .then(|| ((total_ttft_sum / total_ttft_cnt as f64) * 10.0).round() / 10.0);
        totals.avg_tps = (total_tps_cnt > 0)
            .then(|| ((total_tps_sum / total_tps_cnt as f64) * 10.0).round() / 10.0);

        let mut by_model: Vec<AgentModelUsageStat> = model_map
            .into_values()
            .map(|m| AgentModelUsageStat {
                model: m.model,
                provider: m.provider,
                messages: m.messages,
                prompt_tokens: m.prompt_tokens,
                completion_tokens: m.completion_tokens,
                total_tokens: m.total_tokens,
                cache_read_tokens: m.cache_read_tokens,
                cache_write_tokens: m.cache_write_tokens,
                avg_ttft_ms: (m.ttft_cnt > 0)
                    .then(|| ((m.ttft_sum / m.ttft_cnt as f64) * 10.0).round() / 10.0),
                avg_tps: (m.tps_cnt > 0)
                    .then(|| ((m.tps_sum / m.tps_cnt as f64) * 10.0).round() / 10.0),
            })
            .collect();
        by_model.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));

        let by_day: Vec<AgentDailyUsageStat> = day_map.into_values().collect();

        let current_session = current_session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|sid| session_map.get(sid).cloned());

        let mut by_session: Vec<AgentSessionUsageStat> = session_map.into_values().collect();
        by_session.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| b.last_active_at.cmp(&a.last_active_at))
        });
        by_session.truncate(30);

        Ok(AgentUsageStats {
            days,
            totals,
            current_session,
            by_model,
            by_day,
            by_session,
        })
    }

    // ─── Turn Workbench Ops & Session Snapshots ────────────────────────────

    pub fn record_turn_op(
        &self,
        session_id: &str,
        message_id: &str,
        tool_name: &str,
        op_kind: &str,
        summary: &str,
        before_json: Option<&Value>,
        after_json: Option<&Value>,
    ) -> AppResult<TurnWorkbenchOp> {
        let conn = self.lock_conn();
        let next_seq: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM agent_turn_ops
                 WHERE session_id = ?1 AND message_id = ?2",
                params![session_id, message_id],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let id = new_id();
        let now = now_ms();
        let before_str = before_json.map(|v| v.to_string());
        let after_str = after_json.map(|v| v.to_string());
        conn.execute(
            "INSERT INTO agent_turn_ops
                (id, session_id, message_id, seq, tool_name, op_kind, summary, before_json, after_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                id,
                session_id,
                message_id,
                next_seq,
                tool_name,
                op_kind,
                summary,
                before_str,
                after_str,
                now
            ],
        )?;
        Ok(TurnWorkbenchOp {
            id,
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            seq: next_seq,
            tool_name: tool_name.to_string(),
            op_kind: op_kind.to_string(),
            summary: summary.to_string(),
            before_json: before_json.cloned(),
            after_json: after_json.cloned(),
            created_at: now,
        })
    }

    fn map_turn_op_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TurnWorkbenchOp> {
        let before_raw: Option<String> = r.get(7)?;
        let after_raw: Option<String> = r.get(8)?;
        Ok(TurnWorkbenchOp {
            id: r.get(0)?,
            session_id: r.get(1)?,
            message_id: r.get(2)?,
            seq: r.get(3)?,
            tool_name: r.get(4)?,
            op_kind: r.get(5)?,
            summary: r.get(6)?,
            before_json: before_raw.and_then(|s| serde_json::from_str(&s).ok()),
            after_json: after_raw.and_then(|s| serde_json::from_str(&s).ok()),
            created_at: r.get(9)?,
        })
    }

    pub fn list_turn_ops_for_session(&self, session_id: &str) -> AppResult<Vec<TurnWorkbenchOp>> {
        let conn = self.lock_conn();
        Self::list_turn_ops_for_session_conn(&conn, session_id)
    }

    fn list_turn_ops_for_session_conn(
        conn: &Connection,
        session_id: &str,
    ) -> AppResult<Vec<TurnWorkbenchOp>> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, message_id, seq, tool_name, op_kind, summary,
                    before_json, after_json, created_at
             FROM agent_turn_ops
             WHERE session_id = ?1
             ORDER BY created_at ASC, seq ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id], Self::map_turn_op_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// 列出从指定用户消息起（含该条及其后所有消息）对应的工作台变更记录（按执行时间正序）。
    pub fn list_turn_ops_from_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> AppResult<Vec<TurnWorkbenchOp>> {
        let conn = self.lock_conn();
        let anchor: Option<(i64, i64)> = conn
            .query_row(
                "SELECT created_at, rowid FROM agent_messages WHERE id = ?1 AND session_id = ?2",
                params![message_id, session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((created_at, rowid)) = anchor else {
            return Err(AppError::NotFound(format!("message not found: {message_id}")));
        };
        let mut stmt = conn.prepare(
            "SELECT id, session_id, message_id, seq, tool_name, op_kind, summary,
                    before_json, after_json, created_at
             FROM agent_turn_ops
             WHERE session_id = ?1
               AND message_id IN (
                   SELECT id FROM agent_messages
                   WHERE session_id = ?1
                     AND (created_at > ?2 OR (created_at = ?2 AND rowid >= ?3))
               )
             ORDER BY created_at ASC, seq ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(
            params![session_id, created_at, rowid],
            Self::map_turn_op_row,
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn preview_withdraw(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> AppResult<WithdrawPreview> {
        let conn = self.lock_conn();
        let anchor: Option<(i64, i64)> = conn
            .query_row(
                "SELECT created_at, rowid FROM agent_messages WHERE id = ?1 AND session_id = ?2",
                params![message_id, session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (created_at, rowid) = anchor
            .ok_or_else(|| AppError::NotFound(format!("message not found: {message_id}")))?;
        let removed_message_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM agent_messages
             WHERE session_id = ?1
               AND (created_at > ?2 OR (created_at = ?2 AND rowid >= ?3))",
            params![session_id, created_at, rowid],
            |r| r.get(0),
        )?;
        let removed_turn_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM agent_messages
             WHERE session_id = ?1 AND role = 'user'
               AND (created_at > ?2 OR (created_at = ?2 AND rowid >= ?3))",
            params![session_id, created_at, rowid],
            |r| r.get(0),
        )?;
        drop(conn);
        let ops = self.list_turn_ops_from_message(session_id, message_id)?;
        let changes: Vec<WithdrawChangeSummary> = ops
            .into_iter()
            .map(|op| WithdrawChangeSummary {
                tool_name: op.tool_name,
                op_kind: op.op_kind,
                summary: op.summary,
            })
            .collect();
        Ok(WithdrawPreview {
            message_id: message_id.to_string(),
            removed_message_count,
            removed_turn_count,
            has_workbench_changes: !changes.is_empty(),
            changes,
        })
    }

    pub fn create_snapshot(
        &self,
        session_id: &str,
        label: &str,
        trigger_kind: &str,
        anchor_message_id: Option<&str>,
        rolled_back_workbench: bool,
        studio_state: Option<&Value>,
    ) -> AppResult<AgentSnapshotSummary> {
        let loaded = self.load_session(session_id)?;
        let turn_ops = self.list_turn_ops_for_session(session_id)?;
        let id = new_id();
        let now = now_ms();
        let message_count = loaded.messages.len() as i64;
        let workbench_change_count = turn_ops.len() as i64;
        let messages_json = serde_json::to_string(&loaded.messages)?;
        let turn_ops_json = serde_json::to_string(&turn_ops)?;
        let studio_state_json = studio_state.map(|v| v.to_string());
        let label_clean = {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                "会话快照".to_string()
            } else {
                trimmed.chars().take(120).collect::<String>()
            }
        };

        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO agent_snapshots
                (id, session_id, label, trigger_kind, anchor_message_id, message_count,
                 messages_json, turn_ops_json, rolled_back_workbench, studio_state_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                session_id,
                label_clean,
                trigger_kind,
                anchor_message_id,
                message_count,
                messages_json,
                turn_ops_json,
                if rolled_back_workbench { 1 } else { 0 },
                studio_state_json,
                now
            ],
        )?;
        // 每个会话自动快照最多保留最近 30 条，手动快照不自动裁剪
        if trigger_kind != "manual" {
            let _ = conn.execute(
                "DELETE FROM agent_snapshots
                 WHERE session_id = ?1 AND trigger_kind != 'manual'
                   AND id NOT IN (
                       SELECT id FROM agent_snapshots
                       WHERE session_id = ?1 AND trigger_kind != 'manual'
                       ORDER BY created_at DESC LIMIT 30
                   )",
                params![session_id],
            );
        }
        Ok(AgentSnapshotSummary {
            id,
            session_id: session_id.to_string(),
            label: label_clean,
            trigger_kind: trigger_kind.to_string(),
            anchor_message_id: anchor_message_id.map(str::to_string),
            message_count,
            workbench_change_count,
            rolled_back_workbench,
            created_at: now,
        })
    }

    pub fn list_snapshots(&self, session_id: &str) -> AppResult<Vec<AgentSnapshotSummary>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, label, trigger_kind, anchor_message_id,
                    message_count, turn_ops_json, rolled_back_workbench, created_at
             FROM agent_snapshots
             WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map(params![session_id], |r| {
            let ops_raw: String = r.get(6)?;
            let workbench_change_count = serde_json::from_str::<Vec<Value>>(&ops_raw)
                .map(|v| v.len() as i64)
                .unwrap_or(0);
            Ok(AgentSnapshotSummary {
                id: r.get(0)?,
                session_id: r.get(1)?,
                label: r.get(2)?,
                trigger_kind: r.get(3)?,
                anchor_message_id: r.get(4)?,
                message_count: r.get(5)?,
                workbench_change_count,
                rolled_back_workbench: r.get::<_, i64>(7)? != 0,
                created_at: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_snapshot(
        &self,
        session_id: &str,
        snapshot_id: &str,
    ) -> AppResult<AgentSnapshotRecord> {
        let conn = self.lock_conn();
        let row = conn
            .query_row(
                "SELECT id, session_id, label, trigger_kind, anchor_message_id, message_count,
                        messages_json, turn_ops_json, rolled_back_workbench, studio_state_json, created_at
                 FROM agent_snapshots
                 WHERE id = ?1 AND session_id = ?2",
                params![snapshot_id, session_id],
                |r| {
                    let messages_raw: String = r.get(6)?;
                    let ops_raw: String = r.get(7)?;
                    let studio_raw: Option<String> = r.get(9)?;
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                        messages_raw,
                        ops_raw,
                        r.get::<_, i64>(8)? != 0,
                        studio_raw,
                        r.get::<_, i64>(10)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("snapshot not found: {snapshot_id}")))?;
        let messages: Vec<AgentMessage> = serde_json::from_str(&row.6).unwrap_or_default();
        let turn_ops: Vec<TurnWorkbenchOp> = serde_json::from_str(&row.7).unwrap_or_default();
        let studio_state = row
            .9
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        Ok(AgentSnapshotRecord {
            id: row.0,
            session_id: row.1,
            label: row.2,
            trigger_kind: row.3,
            anchor_message_id: row.4,
            message_count: row.5,
            messages,
            turn_ops,
            rolled_back_workbench: row.8,
            studio_state,
            created_at: row.10,
        })
    }

    pub fn delete_snapshot(&self, session_id: &str, snapshot_id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM agent_snapshots WHERE id = ?1 AND session_id = ?2",
            params![snapshot_id, session_id],
        )?;
        Ok(())
    }

    /// 用快照完整覆盖当前会话的消息、附件绑定与轮次变更记录（单事务）。
    pub fn replace_session_from_snapshot(
        &self,
        session_id: &str,
        snapshot: &AgentSnapshotRecord,
    ) -> AppResult<SessionWithMessages> {
        {
            let mut conn = self.lock_conn();
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM agent_turn_ops WHERE session_id = ?1",
                params![session_id],
            )?;
            tx.execute(
                "DELETE FROM agent_messages WHERE session_id = ?1",
                params![session_id],
            )?;
            for msg in &snapshot.messages {
                let params_json = serde_json::to_string(&msg.params)?;
                tx.execute(
                    "INSERT INTO agent_messages (id, session_id, role, text, params_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        msg.id,
                        session_id,
                        msg.role,
                        msg.text,
                        params_json,
                        msg.created_at
                    ],
                )?;
                for att in &msg.attachments {
                    tx.execute(
                        "INSERT OR REPLACE INTO agent_attachments
                            (id, session_id, message_id, role, mime, rel_path, blob_hash,
                             width, height, bytes, ord, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                        params![
                            att.id,
                            session_id,
                            msg.id,
                            att.role,
                            att.mime,
                            att.rel_path,
                            att.blob_hash,
                            att.width,
                            att.height,
                            att.bytes,
                            att.ord,
                            att.created_at
                        ],
                    )?;
                }
            }
            for op in &snapshot.turn_ops {
                let before_str = op.before_json.as_ref().map(|v| v.to_string());
                let after_str = op.after_json.as_ref().map(|v| v.to_string());
                tx.execute(
                    "INSERT INTO agent_turn_ops
                        (id, session_id, message_id, seq, tool_name, op_kind, summary,
                         before_json, after_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        op.id,
                        session_id,
                        op.message_id,
                        op.seq,
                        op.tool_name,
                        op.op_kind,
                        op.summary,
                        before_str,
                        after_str,
                        op.created_at
                    ],
                )?;
            }
            tx.execute(
                "UPDATE agent_sessions SET updated_at = ?1 WHERE id = ?2",
                params![now_ms(), session_id],
            )?;
            tx.commit()?;
        }
        self.load_session(session_id)
    }

    /// 从历史 Agent 对话记录中回溯某张图库作品对应的 `ComicTypeset(draw_bubbles)` 气泡参数。
    /// 用于兼容旧版本已嵌字但尚未在 `artwork.params.comicBubbles` 落盘的图库作品。
    pub fn find_comic_bubbles_for_artwork(
        &self,
        artwork_id: Option<&str>,
        blob_hash: Option<&str>,
    ) -> Option<Value> {
        let aid = artwork_id.map(str::trim).filter(|s| !s.is_empty());
        let bhash = blob_hash
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        if aid.is_none() && bhash.is_none() {
            return None;
        }
        let conn = self.conn.lock().ok()?;
        let mut stmt = conn
            .prepare(
                "SELECT params_json FROM agent_messages
                 WHERE role = 'assistant'
                   AND params_json IS NOT NULL
                   AND params_json LIKE '%ComicTypeset%'
                   AND params_json LIKE '%draw_bubbles%'
                 ORDER BY created_at DESC
                 LIMIT 300",
            )
            .ok()?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .ok()?;

        for row in rows.flatten() {
            let Ok(val) = serde_json::from_str::<Value>(&row) else {
                continue;
            };
            let Some(blocks) = val.get("blocks").and_then(Value::as_array) else {
                continue;
            };
            for block in blocks.iter().rev() {
                if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                    continue;
                }
                let raw_tool = block.get("tool").and_then(Value::as_str).unwrap_or("");
                let output = block.get("output");
                let input = block.get("input");
                let (effective_tool, effective_input) = if raw_tool == "FixToolCall" {
                    let amended = output
                        .and_then(|o| o.get("amended_tool"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let set_in = input.and_then(|i| i.get("set"));
                    (amended, set_in)
                } else {
                    (raw_tool, input)
                };
                if effective_tool != "ComicTypeset" {
                    continue;
                }
                let act = effective_input
                    .and_then(|i| i.get("action"))
                    .and_then(Value::as_str)
                    .or_else(|| output.and_then(|o| o.get("action")).and_then(Value::as_str))
                    .unwrap_or("");
                if act != "draw_bubbles" {
                    continue;
                }

                let mut matched = false;
                if let Some(target_aid) = aid {
                    if output
                        .and_then(|o| o.get("savedArtworkId"))
                        .and_then(Value::as_str)
                        == Some(target_aid)
                    {
                        matched = true;
                    }
                }
                if !matched {
                    if let Some(ref target_hash) = bhash {
                        let out_hash = output
                            .and_then(|o| o.get("blobHash"))
                            .and_then(Value::as_str)
                            .map(|s| s.trim().to_ascii_lowercase());
                        if out_hash.as_deref() == Some(target_hash.as_str()) {
                            matched = true;
                        }
                        if !matched {
                            if let Some(u) = output.and_then(|o| o.get("url")).and_then(Value::as_str) {
                                if u.to_ascii_lowercase().contains(target_hash.as_str()) {
                                    matched = true;
                                }
                            }
                        }
                        if !matched {
                            if let Some(imgs) = output
                                .and_then(|o| o.get("images"))
                                .and_then(Value::as_array)
                            {
                                for img in imgs {
                                    if let Some(u) = img.get("url").and_then(Value::as_str) {
                                        if u.to_ascii_lowercase().contains(target_hash.as_str()) {
                                            matched = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if !matched {
                    continue;
                }

                if let Some(cb) = output
                    .and_then(|o| o.get("comicBubbles"))
                    .filter(|v| v.is_object())
                {
                    return Some(cb.clone());
                }

                let bubbles = effective_input
                    .and_then(|i| i.get("bubbles"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if bubbles.is_empty() {
                    continue;
                }
                let src_hash = output
                    .and_then(|o| o.get("sourceBlobHash"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        effective_input
                            .and_then(|i| i.get("blob_hash"))
                            .and_then(Value::as_str)
                    })
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let src_artwork_id = effective_input
                    .and_then(|i| i.get("artwork_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let font = effective_input
                    .and_then(|i| i.get("font"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                return Some(serde_json::json!({
                    "sourceBlobHash": src_hash,
                    "sourceArtworkId": src_artwork_id,
                    "font": font,
                    "bubbles": bubbles,
                }));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_and_message_crud() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentStore::open(dir.path()).unwrap();
        let sess = store
            .create_session(Some("测试会话"), Some("openai"), Some("gpt-4.1"), None, None, false)
            .unwrap();
        assert_eq!(sess.title, "测试会话");
        store
            .insert_message(&sess.id, "user", Some("hello"), None)
            .unwrap();
        let loaded = store.load_session(&sess.id).unwrap();
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].text.as_deref(), Some("hello"));
        assert_eq!(store.list_sessions().unwrap().len(), 1);
        store.delete_session(&sess.id).unwrap();
        assert!(store.list_sessions().unwrap().is_empty());
    }

    #[test]
    fn turn_ops_and_snapshot_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentStore::open(dir.path()).unwrap();
        let sess = store
            .create_session(Some("快照测试"), Some("openai"), Some("gpt-4.1"), None, None, false)
            .unwrap();
        let m1 = store
            .insert_message(&sess.id, "user", Some("第一轮"), None)
            .unwrap();
        let _a1 = store
            .insert_message(&sess.id, "assistant", Some("回复一"), None)
            .unwrap();
        let m2 = store
            .insert_message(&sess.id, "user", Some("第二轮修改文档"), None)
            .unwrap();
        let _a2 = store
            .insert_message(&sess.id, "assistant", Some("已修改"), None)
            .unwrap();

        store
            .record_turn_op(
                &sess.id,
                &m2.id,
                "GalleryProject",
                "doc_update",
                "更新文档「角色设定」",
                Some(&serde_json::json!({ "docId": "d1", "content": "old" })),
                Some(&serde_json::json!({ "docId": "d1", "content": "new" })),
            )
            .unwrap();

        let preview = store.preview_withdraw(&sess.id, &m2.id).unwrap();
        assert_eq!(preview.removed_message_count, 2);
        assert_eq!(preview.removed_turn_count, 1);
        assert!(preview.has_workbench_changes);
        assert_eq!(preview.changes.len(), 1);

        let snap = store
            .create_snapshot(&sess.id, "撤回前快照", "auto_withdraw", Some(&m2.id), true, None)
            .unwrap();
        assert_eq!(snap.message_count, 4);
        assert_eq!(snap.workbench_change_count, 1);

        let (text, _atts) = store.withdraw_message(&sess.id, &m2.id).unwrap();
        assert_eq!(text, "第二轮修改文档");
        assert_eq!(store.load_session(&sess.id).unwrap().messages.len(), 2);
        assert!(store.list_turn_ops_for_session(&sess.id).unwrap().is_empty());

        let rec = store.get_snapshot(&sess.id, &snap.id).unwrap();
        let restored = store.replace_session_from_snapshot(&sess.id, &rec).unwrap();
        assert_eq!(restored.messages.len(), 4);
        assert_eq!(restored.messages[0].id, m1.id);
        assert_eq!(restored.messages[2].id, m2.id);
        assert_eq!(store.list_turn_ops_for_session(&sess.id).unwrap().len(), 1);
    }

    #[test]
    fn find_comic_bubbles_recovers_from_legacy_tool_message() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentStore::open(dir.path()).unwrap();
        let sess = store
            .create_session(Some("嵌字回溯测试"), Some("openai"), Some("gpt-4.1"), None, None, false)
            .unwrap();
        let params = serde_json::json!({
            "blocks": [
                {
                    "type": "tool_use",
                    "tool": "ComicTypeset",
                    "input": {
                        "action": "draw_bubbles",
                        "blob_hash": "clean_base_hash_123",
                        "bubbles": [
                            { "x": 0.25, "y": 0.3, "text": "旧版台词", "style": "speech" }
                        ]
                    },
                    "output": {
                        "action": "draw_bubbles",
                        "blobHash": "rendered_out_hash_456",
                        "savedArtworkId": "art_legacy_1",
                        "images": [{ "url": "/api/blobs/rendered_out_hash_456" }]
                    }
                }
            ]
        });
        store
            .insert_message(&sess.id, "assistant", Some("完成嵌字"), Some(&params))
            .unwrap();

        let by_id = store
            .find_comic_bubbles_for_artwork(Some("art_legacy_1"), None)
            .expect("should recover by artwork id");
        assert_eq!(by_id["sourceBlobHash"], "clean_base_hash_123");
        assert_eq!(by_id["bubbles"].as_array().unwrap().len(), 1);

        let by_hash = store
            .find_comic_bubbles_for_artwork(None, Some("rendered_out_hash_456"))
            .expect("should recover by output blob hash");
        assert_eq!(by_hash["sourceBlobHash"], "clean_base_hash_123");
    }
}
