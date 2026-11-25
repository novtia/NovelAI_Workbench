//! Agent 独立 SQLite 存储层：`agent.sqlite`。
//! 与工作台的 `events.sqlite` 完全隔离，不影响事件哈希链与投影校验。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use super::error::{AppError, AppResult};
use super::types::{
    AgentAttachment, AgentMessage, AgentSession, AgentSessionSummary, AgentSettings, CustomAgent,
    ModelParamSettings, SessionWithMessages, DEFAULT_HISTORY_TURNS,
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
    agent_type          TEXT NOT NULL DEFAULT 'general-purpose',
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
                agent_type: r.get(4)?,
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
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("general-purpose")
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
                    agent_type: r.get(4)?,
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
                s.agent_type = a.trim().to_string();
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
}
