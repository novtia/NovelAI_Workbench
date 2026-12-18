//! 内置 Agent 定义（面向画师串工作台）。
//!
//! 统一以完整 Agent 架构为默认底座（拥有完整工具池 `["*"]`，无模式切换）：
//! - `default`：统一默认创作模式（NSFW 单张插画 / R18 CG + 单分镜连续差分漫画；多格整页漫画通过内置 Skill `multi-panel-comic` 按需加载）
//! - `fork`：后台协作画手子代理

use crate::contexts::agent::ai::agent::config::definition::{AgentDefinition, AgentSource};
use crate::contexts::agent::ai::agent::config::prompts;

pub const AGENT_DEFAULT: &str = "default";
pub const AGENT_FORK: &str = "fork";

/// 将历史会话或外部传入的旧 `agent_type` 归一化为当前有效标识：
/// - `""` / `"default"` / `"comic"` / `"single_panel_comic"` / `"general-purpose"` / `"chat"` / `"Plan"` -> `"default"`
/// - 其余自定义子代理标识保持原样。
pub fn normalize_agent_type(raw: &str) -> &str {
    match raw.trim() {
        "" | "default" | "comic" | "single_panel_comic" | "general-purpose" | "chat" | "Plan" => {
            AGENT_DEFAULT
        }
        other => other,
    }
}

pub fn builtin_definitions() -> Vec<AgentDefinition> {
    vec![default_agent(), fork()]
}

fn default_agent() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(AGENT_DEFAULT, prompts::default_mode_prompt());
    d.when_to_use = prompts::DEFAULT_WHEN_TO_USE.into();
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
