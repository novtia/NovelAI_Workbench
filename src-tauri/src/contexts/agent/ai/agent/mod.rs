//! Agent subsystem.
//!
//! This module mirrors the architecture documented in
//! `claude-code/docs/agent-architecture.md` and `context-memory-architecture.md`,
//! adapted to this project's Tauri + Rust runtime.
//!
//! # Module map
//!
//! ```text
//!   agent/
//!     types.rs       shared primitives (AgentId, MessageEvent, ...)
//!
//!     core/          ── runtime bedrock; no provider IO
//!       permission   permission mode + resolver
//!       context      ToolUseContext — per-agent isolation boundary
//!       task         Task / TaskStore lifecycle
//!       attachment   hidden user-meta messages + NotificationQueue
//!
//!     config/        ── static configuration; no runtime state
//!       definition   AgentDefinition + AgentSource priority
//!       builtin      hard-coded built-in agent prompts
//!       registry     load / merge / filter definitions
//!       mcp          MCP-server availability registry
//!
//!     memory/        ── L2..L4 context-memory layers
//!       (mod.rs)     traits: AutoMemory, AgentMemory, ...
//!
//!     tools/         ── tool trait + built-in tools
//!       (mod.rs)     Tool trait, ToolPool, ToolInvocation, ...
//!       fs           FileReadTool
//!       edit         FileWriteTool, FileEditTool
//!       bash         BashTool
//!       agent_tool   the `Agent` meta-tool: spawn sub-agents
//!
//!     exec/          ── execution; the only layer that knows providers
//!       query        QueryEngine trait + request/result types
//!       engine       ProviderEngine + ProviderQueryEngine + run_chat_request
//!       runner       run_agent — drives a child agent end-to-end
//! ```
//!
//! # Call chain
//!
//! ```text
//!   AgentTool        ── entry / router / lifecycle glue (tools/agent_tool)
//!     │
//!     ▼
//!   run_agent        ── builds child run context, drives QueryEngine
//!     │
//!     ▼
//!   ProviderEngine   ── single-turn provider call (chat path)
//!   QueryEngine      ── multi-turn text + tool loop
//!     │
//!     ▼
//!   ToolUseContext   ── isolation boundary per agent
//!   ToolPool         ── filtered, deny-listed tool set
//!
//!   TaskStore        ── pending / running / completed tasks
//!   NotificationQueue── async <task-notification> injection
//! ```
//!
//! Primary session chat flows through [`exec::runner::run_agent`] with
//! [`exec::engine::ProviderQueryEngine`] (definition system prompt, tool
//! loop, task tracking). [`exec::engine::run_chat_request`] remains a thin
//! helper for single-shot provider calls without composing agent prompts.
//!
//! The submodules below intentionally publish more surface than the rest
//! of the crate currently consumes — they are the public API for code
//! that will be added in subsequent steps (tool-loop engine, MCP
//! integration, etc.). Silence dead-code warnings at the module boundary
//! rather than scattering attributes across every type.

#![allow(dead_code)]

pub mod config;
pub mod core;
pub mod exec;
pub mod tools;
pub mod types;

mod re_exports {
    #![allow(unused_imports)]
    pub use super::tools::agent_tool::{AgentInvocation, AgentTool, AgentToolResult};
    pub use super::tools::todo::TodoListTool;
    pub use super::tools::{Tool, ToolInvocation, ToolPool, ToolResult, ToolSpec};
    pub use super::core::attachment::{
        Attachment, AttachmentKind, NotificationQueue, TaskNotification,
    };
    pub use super::core::context::{ToolUseContext, ToolUseContextBuilder};
    pub use super::core::permission::{
        command_is_catastrophic, is_shell_tool, is_write_tool, split_command_segments,
        AllowAllResolver, DefaultModeResolver, PermissionDecision, PermissionMode,
        PermissionResolver, PlanModeResolver, BASH_WRITE_PREFIXES, WRITE_TOOLS,
    };
    pub use super::core::task::{Task, TaskId, TaskKind, TaskState, TaskStore};
    pub use super::config::definition::{AgentDefinition, AgentSource, Isolation};
    pub use super::config::mcp::{McpRegistry, StaticMcpRegistry};
    pub use super::config::registry::AgentRegistry;
    pub use super::exec::engine::{
        inject_attachments_into_history, run_chat_request, AgentChatOutcome, EngineTurn,
        ProviderEngine, ProviderQueryEngine, ToolUseRequest,
    };
    pub use super::exec::query::{QueryEngine, QueryRequest, QueryResult};
    pub use super::exec::runner::{run_agent, RunAgentParams, RunAgentResult};
    pub use super::types::{
        AgentId, AgentRunMode, MessageEvent, MessageId, MessageRole, QuerySource,
    };
}

pub use re_exports::*;
