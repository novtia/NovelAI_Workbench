#![allow(dead_code, unused_imports)]

pub mod agent;
pub mod block_timeline;
pub mod chat;
pub mod http_proxy;
pub mod parameters;
pub mod providers;
pub mod rewrite_cot;
pub mod router;
pub mod stream_split;
pub mod tokens;

/// Lightweight stubs so MoyanAgent's engine/runner compile cleanly without extra log tables.
pub mod session_log {
    use crate::contexts::agent::ai::agent::tools::ToolResult;
    use crate::contexts::agent::ai::chat::GenerateResponse;
    use crate::contexts::agent::ai::token_log::LogContext;

    #[derive(Debug, Default)]
    pub struct SessionLogger;

    impl SessionLogger {
        #[allow(clippy::too_many_arguments)]
        pub fn log_assistant_turn(
            &self,
            _ctx: &LogContext,
            _turn: u32,
            _model: &str,
            _provider: &str,
            _response: &GenerateResponse,
            _started_at: i64,
            _elapsed_ms: i64,
        ) {
        }

        pub fn log_tool_call(
            &self,
            _ctx: &LogContext,
            _tool: &str,
            _input: &serde_json::Value,
            _result: &ToolResult,
            _started_at: i64,
            _elapsed_ms: i64,
        ) {
        }
    }
}

pub mod token_log {
    use crate::contexts::agent::ai::agent::tools::ToolResult;
    use crate::contexts::agent::ai::tokens::TokenUsage;

    #[derive(Debug, Clone, Default)]
    pub struct LogContext {
        pub session_id: Option<String>,
        pub correlation_id: Option<String>,
        pub agent_id: Option<String>,
        pub agent_type: Option<String>,
    }

    #[derive(Debug, Clone)]
    pub struct ApiCallLog {
        pub ctx: LogContext,
        pub turn_index: u32,
        pub model: String,
        pub provider: String,
        pub usage: TokenUsage,
    }

    #[derive(Debug, Clone)]
    pub struct ToolCallLog {
        pub ctx: LogContext,
        pub tool_name: String,
        pub result: ToolResult,
        pub input: serde_json::Value,
    }

    #[derive(Debug, Default)]
    pub struct TokenStatsRecorder;

    impl TokenStatsRecorder {
        pub fn log_api_call(&self, _entry: ApiCallLog) {}
        pub fn log_tool_call(&self, _entry: ToolCallLog) {}
    }
}
