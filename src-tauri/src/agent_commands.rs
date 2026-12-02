//! Agent 相关的 Tauri IPC 命令。

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::State;

use crate::app::Services;
use crate::contexts::agent::types::ModelParamSettings;
use crate::kernel::DomainError;

type S<'a> = State<'a, Arc<Services>>;
type R = Result<Value, DomainError>;

#[tauri::command(async)]
pub fn agent_get_settings(s: S<'_>) -> R {
    let settings = s.agent.get_settings().map_err(DomainError::from)?;
    Ok(json!({ "settings": settings }))
}

#[tauri::command(async)]
pub fn agent_put_settings(s: S<'_>, patch: Value) -> R {
    let settings = s.agent.update_settings(&patch).map_err(DomainError::from)?;
    Ok(json!({ "settings": settings }))
}

#[tauri::command(async)]
pub fn agent_list_providers(s: S<'_>) -> R {
    Ok(json!({ "providers": s.agent.list_providers() }))
}

#[tauri::command(async)]
pub fn agent_save_provider(s: S<'_>, id: Option<String>, patch: Value) -> R {
    let provider = s
        .agent
        .save_provider(id.as_deref(), &patch)
        .map_err(DomainError::from)?;
    Ok(json!({ "provider": provider, "providers": s.agent.list_providers() }))
}

#[tauri::command(async)]
pub fn agent_delete_provider(s: S<'_>, id: String) -> R {
    s.agent.delete_provider(&id).map_err(DomainError::from)?;
    Ok(json!({ "providers": s.agent.list_providers() }))
}

#[tauri::command]
pub async fn agent_fetch_models(
    s: S<'_>,
    provider_id: Option<String>,
    sdk: String,
    endpoint: String,
    api_key: Option<String>,
) -> R {
    let models = s
        .agent
        .fetch_provider_models(provider_id.as_deref(), &sdk, &endpoint, api_key.as_deref())
        .await
        .map_err(DomainError::from)?;
    Ok(json!({ "models": models }))
}

#[tauri::command(async)]
pub fn agent_list_tools(s: S<'_>) -> R {
    let tools = s.agent.list_tools().map_err(DomainError::from)?;
    Ok(json!({ "tools": tools }))
}

#[tauri::command(async)]
pub fn agent_list_agents(s: S<'_>) -> R {
    let agents = s.agent.list_agents().map_err(DomainError::from)?;
    let custom = s.agent.list_custom_agents().map_err(DomainError::from)?;
    Ok(json!({ "agents": agents, "customAgents": custom }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCustomAgentArgs {
    pub agent_type: Option<String>,
    pub name: String,
    #[serde(default)]
    pub when_to_use: String,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

#[tauri::command(async)]
pub fn agent_save_custom_agent(s: S<'_>, args: SaveCustomAgentArgs) -> R {
    let agent = s
        .agent
        .save_custom_agent(
            args.agent_type.as_deref(),
            &args.name,
            &args.when_to_use,
            &args.system_prompt,
            args.model.as_deref(),
            &args.tools,
        )
        .map_err(DomainError::from)?;
    Ok(json!({ "agent": agent }))
}

#[tauri::command(async)]
pub fn agent_delete_custom_agent(s: S<'_>, agent_type: String) -> R {
    s.agent
        .delete_custom_agent(&agent_type)
        .map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

// ─── Local Progressive-Disclosure Skills ───────────────────────────────────

#[tauri::command(async)]
pub fn agent_list_skills(s: S<'_>) -> R {
    let skills = s.agent.list_skills().map_err(DomainError::from)?;
    Ok(json!({
        "rootDir": s.agent.skills_root_dir(),
        "skills": skills,
    }))
}

#[tauri::command(async)]
pub fn agent_get_skill(s: S<'_>, skill_id: String) -> R {
    let skill = s.agent.get_skill(&skill_id).map_err(DomainError::from)?;
    Ok(json!({ "skill": skill }))
}

#[tauri::command(async)]
pub fn agent_save_skill(
    s: S<'_>,
    args: crate::contexts::agent::skills::SaveSkillInput,
) -> R {
    let skill = s.agent.save_skill(&args).map_err(DomainError::from)?;
    Ok(json!({ "skill": skill }))
}

#[tauri::command(async)]
pub fn agent_delete_skill(s: S<'_>, skill_id: String) -> R {
    s.agent.delete_skill(&skill_id).map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command(async)]
pub fn agent_read_skill_resource(
    s: S<'_>,
    skill_id: String,
    resource_path: String,
) -> R {
    let content = s
        .agent
        .read_skill_resource(&skill_id, &resource_path)
        .map_err(DomainError::from)?;
    Ok(json!({ "content": content }))
}

#[tauri::command(async)]
pub fn agent_save_skill_resource(
    s: S<'_>,
    skill_id: String,
    resource_path: String,
    content: String,
) -> R {
    let skill = s
        .agent
        .save_skill_resource(&skill_id, &resource_path, &content)
        .map_err(DomainError::from)?;
    Ok(json!({ "skill": skill }))
}

#[tauri::command(async)]
pub fn agent_delete_skill_resource(
    s: S<'_>,
    skill_id: String,
    resource_path: String,
) -> R {
    let skill = s
        .agent
        .delete_skill_resource(&skill_id, &resource_path)
        .map_err(DomainError::from)?;
    Ok(json!({ "skill": skill }))
}

#[tauri::command(async)]
pub fn agent_open_skills_dir(s: S<'_>) -> R {
    let dir = s.agent.skills.ensure_root().map_err(DomainError::from)?;
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map_err(|e| DomainError::internal(format!("打开目录失败: {e}")))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map_err(|e| DomainError::internal(format!("打开目录失败: {e}")))?;
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| DomainError::internal(format!("打开目录失败: {e}")))?;
    }
    Ok(json!({ "ok": true, "rootDir": dir.to_string_lossy() }))
}

// ─── Sessions ──────────────────────────────────────────────────────────────

#[tauri::command(async)]
pub fn agent_list_sessions(s: S<'_>) -> R {
    let sessions = s.agent.list_sessions().map_err(DomainError::from)?;
    Ok(json!({ "sessions": sessions }))
}

#[tauri::command(async)]
pub fn agent_usage_stats(
    s: S<'_>,
    days: Option<i64>,
    session_id: Option<String>,
) -> R {
    let stats = s
        .agent
        .get_usage_stats(days, session_id.as_deref())
        .map_err(DomainError::from)?;
    Ok(json!(stats))
}

#[tauri::command(async)]
pub fn agent_create_session(
    s: S<'_>,
    title: Option<String>,
    provider_id: Option<String>,
    model: Option<String>,
    agent_type: Option<String>,
) -> R {
    let session = s
        .agent
        .create_session(
            title.as_deref(),
            provider_id.as_deref(),
            model.as_deref(),
            agent_type.as_deref(),
        )
        .map_err(DomainError::from)?;
    Ok(json!({ "session": session }))
}

#[tauri::command(async)]
pub fn agent_load_session(s: S<'_>, id: String) -> R {
    let data = s.agent.load_session(&id).map_err(DomainError::from)?;
    Ok(json!(data))
}

#[tauri::command(async)]
pub fn agent_rename_session(s: S<'_>, id: String, title: String) -> R {
    s.agent
        .rename_session(&id, &title)
        .map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command(async)]
pub fn agent_delete_session(s: S<'_>, id: String) -> R {
    s.agent.delete_session(&id).map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command(async)]
pub fn agent_update_session_model(
    s: S<'_>,
    id: String,
    provider_id: Option<String>,
    model: Option<String>,
    agent_type: Option<String>,
    llm_params: Option<ModelParamSettings>,
) -> R {
    let session = s
        .agent
        .update_session_model(
            &id,
            provider_id.as_deref(),
            model.as_deref(),
            agent_type.as_deref(),
            llm_params.as_ref(),
        )
        .map_err(DomainError::from)?;
    Ok(json!({ "session": session }))
}

#[tauri::command(async)]
pub fn agent_delete_message(s: S<'_>, id: String) -> R {
    s.agent.delete_message(&id).map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command(async)]
pub fn agent_edit_message(s: S<'_>, id: String, text: String) -> R {
    s.agent
        .update_message_text(&id, &text)
        .map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command(async)]
pub fn agent_preview_withdraw(s: S<'_>, session_id: String, message_id: String) -> R {
    let preview = s
        .agent
        .preview_withdraw(&session_id, &message_id)
        .map_err(DomainError::from)?;
    Ok(serde_json::to_value(preview).unwrap_or_default())
}

#[tauri::command(async)]
pub fn agent_withdraw_message(
    s: S<'_>,
    session_id: String,
    message_id: String,
    rollback_workbench: Option<bool>,
    studio_state: Option<Value>,
) -> R {
    let res = s
        .agent
        .withdraw_message(
            &session_id,
            &message_id,
            rollback_workbench.unwrap_or(false),
            studio_state.as_ref(),
        )
        .map_err(DomainError::from)?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

#[tauri::command(async)]
pub fn agent_list_snapshots(s: S<'_>, session_id: String) -> R {
    let snapshots = s
        .agent
        .list_snapshots(&session_id)
        .map_err(DomainError::from)?;
    Ok(json!({ "snapshots": snapshots }))
}

#[tauri::command(async)]
pub fn agent_create_snapshot(
    s: S<'_>,
    session_id: String,
    label: Option<String>,
    studio_state: Option<Value>,
) -> R {
    let snapshot = s
        .agent
        .create_snapshot(&session_id, label.as_deref(), studio_state.as_ref())
        .map_err(DomainError::from)?;
    Ok(json!({ "snapshot": snapshot }))
}

#[tauri::command(async)]
pub fn agent_restore_snapshot(
    s: S<'_>,
    session_id: String,
    snapshot_id: String,
    restore_workbench: Option<bool>,
    current_studio_state: Option<Value>,
) -> R {
    let res = s
        .agent
        .restore_snapshot(
            &session_id,
            &snapshot_id,
            restore_workbench.unwrap_or(false),
            current_studio_state.as_ref(),
        )
        .map_err(DomainError::from)?;
    Ok(serde_json::to_value(res).unwrap_or_default())
}

#[tauri::command(async)]
pub fn agent_delete_snapshot(s: S<'_>, session_id: String, snapshot_id: String) -> R {
    s.agent
        .delete_snapshot(&session_id, &snapshot_id)
        .map_err(DomainError::from)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command(async)]
pub fn agent_upload_attachment(
    s: S<'_>,
    session_id: String,
    mime: String,
    bytes: Vec<u8>,
) -> R {
    let attachment = s
        .agent
        .upload_attachment(&session_id, &mime, &bytes)
        .map_err(DomainError::from)?;
    Ok(json!({ "attachment": attachment }))
}

#[tauri::command(async)]
pub fn agent_attach_blob(s: S<'_>, session_id: String, blob_hash: String) -> R {
    let attachment = s
        .agent
        .attach_blob(&session_id, &blob_hash)
        .map_err(DomainError::from)?;
    Ok(json!({ "attachment": attachment }))
}

#[tauri::command]
pub async fn agent_send_message(
    s: S<'_>,
    session_id: String,
    prompt: String,
    attachment_ids: Option<Vec<String>>,
) -> R {
    let ids = attachment_ids.unwrap_or_default();
    let (user_message, assistant_message) = s
        .agent
        .send_message(&session_id, &prompt, &ids)
        .await
        .map_err(DomainError::from)?;
    Ok(json!({
        "userMessage": user_message,
        "assistantMessage": assistant_message,
    }))
}

#[tauri::command]
pub async fn agent_regenerate(s: S<'_>, session_id: String, user_message_id: String) -> R {
    let (user_message, assistant_message) = s
        .agent
        .regenerate(&session_id, &user_message_id)
        .await
        .map_err(DomainError::from)?;
    Ok(json!({
        "userMessage": user_message,
        "assistantMessage": assistant_message,
    }))
}

#[tauri::command(async)]
pub fn agent_cancel(s: S<'_>, session_id: String) -> R {
    s.agent.cancel(&session_id);
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn agent_compact_session(s: S<'_>, session_id: String) -> R {
    let message = s
        .agent
        .compact_session(&session_id)
        .await
        .map_err(DomainError::from)?;
    Ok(json!({ "message": message }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerAskUserItem {
    pub prompt: String,
    pub answer: String,
}

#[tauri::command(async)]
pub fn agent_answer_ask_user(
    s: S<'_>,
    session_id: Option<String>,
    prompt_id: String,
    answer: String,
    items: Option<Vec<AnswerAskUserItem>>,
) -> R {
    let pairs: Vec<(String, String)> = items
        .unwrap_or_default()
        .into_iter()
        .map(|i| (i.prompt, i.answer))
        .collect();
    let ok = s
        .agent
        .answer_ask_user(session_id.as_deref(), &prompt_id, answer, pairs);
    Ok(json!({ "ok": ok }))
}

#[tauri::command(async)]
pub fn agent_reply_studio_rpc(
    s: S<'_>,
    request_id: String,
    ok: bool,
    data: Option<Value>,
    error: Option<String>,
) -> R {
    let res = if ok {
        Ok(data.unwrap_or_else(|| json!({})))
    } else {
        Err(error.unwrap_or_else(|| "生图室操作失败".into()))
    };
    let delivered = s.agent.reply_studio_rpc(&request_id, res);
    Ok(json!({ "delivered": delivered }))
}
