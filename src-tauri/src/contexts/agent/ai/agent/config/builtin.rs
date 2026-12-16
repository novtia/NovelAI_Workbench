//! 内置 Agent 定义（面向画师串工作台）。
//!
//! 统一以完整 Agent 架构为默认底座（全部模式均拥有完整工具池 `["*"]`，无只读/聊天阉割模式），
//! 按创作形式提供三大内置模式：
//! - `default`：默认模式（普通画 / 单张插画 / CG，不写漫画/分格/气泡 Tag）
//! - `comic`：漫画模式（多格整页漫画，4–6 格排布 + 气泡嵌字闭环）
//! - `single_panel_comic`：单分镜漫画（一页一主分镜的连续差分图漫画，可选另加 1–2 个分镜叠图）

use crate::contexts::agent::ai::agent::config::definition::{AgentDefinition, AgentSource};
use crate::contexts::agent::ai::agent::config::prompts;

pub const AGENT_DEFAULT: &str = "default";
pub const AGENT_COMIC: &str = "comic";
pub const AGENT_SINGLE_PANEL_COMIC: &str = "single_panel_comic";
pub const AGENT_FORK: &str = "fork";

/// 将历史会话或外部传入的旧 `agent_type` 归一化为当前有效的模式标识：
/// - `""` / `"default"` / `"general-purpose"` / `"chat"` / `"Plan"` -> `"default"`
/// - `"comic"` -> `"comic"`
/// - `"single_panel_comic"` -> `"single_panel_comic"`
/// - 其余自定义子代理标识保持原样。
pub fn normalize_agent_type(raw: &str) -> &str {
    match raw.trim() {
        "" | "default" | "general-purpose" | "chat" | "Plan" => AGENT_DEFAULT,
        "comic" => AGENT_COMIC,
        "single_panel_comic" => AGENT_SINGLE_PANEL_COMIC,
        other => other,
    }
}

pub fn builtin_definitions() -> Vec<AgentDefinition> {
    vec![
        default_agent(),
        comic_agent(),
        single_panel_comic_agent(),
        fork(),
    ]
}

fn default_agent() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(AGENT_DEFAULT, prompts::default_mode_prompt());
    d.when_to_use = prompts::DEFAULT_WHEN_TO_USE.into();
    d.tools = vec!["*".into()];
    d
}

fn comic_agent() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(AGENT_COMIC, prompts::comic_mode_prompt());
    d.when_to_use = prompts::COMIC_WHEN_TO_USE.into();
    d.tools = vec!["*".into()];
    d
}

fn single_panel_comic_agent() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(
        AGENT_SINGLE_PANEL_COMIC,
        prompts::single_panel_comic_prompt(),
    );
    d.when_to_use = prompts::SINGLE_PANEL_COMIC_WHEN_TO_USE.into();
    d.tools = vec!["*".into()];
    d
}

fn fork() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(AGENT_FORK, prompts::FORK_PROMPT);
    d.when_to_use = prompts::FORK_WHEN_TO_USE.into();
    d.background = true;
    d.tools = vec!["*".into()];
    d.source = AgentSource::BuiltIn;
    d
}
