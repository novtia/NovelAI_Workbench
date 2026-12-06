//! 内置 Agent 定义（面向画师串工作台）。

use crate::contexts::agent::ai::agent::config::definition::{AgentDefinition, AgentSource};
use crate::contexts::agent::ai::agent::config::prompts;
use crate::contexts::agent::ai::agent::core::permission::PermissionMode;
use crate::contexts::agent::ai::agent::tools::agent_tool::AGENT_TOOL_NAME;

pub const AGENT_GENERAL_PURPOSE: &str = "general-purpose";
pub const AGENT_CHAT: &str = "chat";
pub const AGENT_PLAN: &str = "Plan";
pub const AGENT_FORK: &str = "fork";

const WRITE_TOOLS: &[&str] = &["NovelAI", "NovelAIInpaint", "TodoList"];

fn read_only_deny() -> Vec<String> {
    let mut v: Vec<String> = WRITE_TOOLS.iter().map(|s| s.to_string()).collect();
    v.push(AGENT_TOOL_NAME.to_string());
    v
}

pub fn builtin_definitions() -> Vec<AgentDefinition> {
    vec![general_purpose(), chat(), plan(), fork()]
}

fn general_purpose() -> AgentDefinition {
    let mut d =
        AgentDefinition::builtin(AGENT_GENERAL_PURPOSE, prompts::general_purpose_prompt());
    d.when_to_use = prompts::GENERAL_PURPOSE_WHEN_TO_USE.into();
    d.tools = vec!["*".into()];
    d
}

fn chat() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(AGENT_CHAT, prompts::chat_prompt());
    d.when_to_use = prompts::CHAT_WHEN_TO_USE.into();
    d.tools = vec![
        "ReadUserInput".into(),
        "ReadSkill".into(),
        "WritePromptCard".into(),
        "AskUser".into(),
        "NovelAI".into(),
        "NovelAIInpaint".into(),
        "StudioWorkspace".into(),
        "ArtistTags".into(),
        "ReadImage".into(),
        "ComicTypeset".into(),
        "ImageOverlay".into(),
        "FixToolCall".into(),
    ];
    d
}

fn plan() -> AgentDefinition {
    let mut d = AgentDefinition::builtin(AGENT_PLAN, prompts::plan_prompt());
    d.when_to_use = prompts::PLAN_WHEN_TO_USE.into();
    d.tools = vec!["*".into()];
    d.disallowed_tools = read_only_deny();
    d.permission_mode = Some(PermissionMode::Plan);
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
