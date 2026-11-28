//! `ReadUserInput` 工具：读取已写入本地 `input.txt` 的用户最新输入内容。
//!
//! 每次用户从输入框提交消息时，`AgentService` 会将原始输入写入
//! `<data_dir>/agent_inputs/<session_id>/input.txt`（并同步一份最新镜像到
//! `<data_dir>/agent_inputs/input.txt`），再由模型主动调用本工具读取。

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};

pub const TOOL_NAME: &str = "ReadUserInput";
pub const INPUT_FILE_NAME: &str = "input.txt";

fn is_safe_session_seg(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains('\0')
}

/// 返回指定会话的 `input.txt` 路径；无有效 session_id 时回退到根目录 `input.txt`。
pub fn input_file_path(input_root: &Path, session_id: Option<&str>) -> PathBuf {
    if let Some(sid) = session_id.map(str::trim).filter(|s| is_safe_session_seg(s)) {
        input_root.join(sid).join(INPUT_FILE_NAME)
    } else {
        input_root.join(INPUT_FILE_NAME)
    }
}

/// 将用户输入写入会话专属 `input.txt`，并同步更新根目录 `input.txt`。
pub fn write_user_input(input_root: &Path, session_id: &str, content: &str) -> AppResult<PathBuf> {
    std::fs::create_dir_all(input_root)?;
    let session_path = input_file_path(input_root, Some(session_id));
    if let Some(parent) = session_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&session_path, content)?;

    let latest_path = input_root.join(INPUT_FILE_NAME);
    if latest_path != session_path {
        let _ = std::fs::write(&latest_path, content);
    }
    Ok(session_path)
}

pub struct ReadUserInputTool {
    spec: ToolSpec,
    input_root: PathBuf,
}

impl ReadUserInputTool {
    pub fn new(input_root: PathBuf) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "读取当前会话中写入到 `input.txt` 的用户最新输入内容。当系统提示用户输入已写入 `input.txt` 时，必须先调用本工具获取完整用户输入，再执行回复或后续操作。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "file": {
                            "type": "string",
                            "description": "要读取的输入文件名，默认为 \"input.txt\"。"
                        }
                    }
                }),
                read_only: true,
                concurrency_safe: true,
            },
            input_root,
        }
    }
}

impl Tool for ReadUserInputTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        if let Some(file) = input.get("file").and_then(Value::as_str) {
            let trimmed = file.trim();
            if !trimmed.is_empty() && trimmed != INPUT_FILE_NAME {
                return Err(AppError::Invalid(format!(
                    "ReadUserInput: 仅支持读取 `{INPUT_FILE_NAME}`"
                )));
            }
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        let input_root = self.input_root.clone();
        Box::pin(async move {
            let primary = input_file_path(&input_root, invocation.context.session_id.as_deref());
            let target = if primary.is_file() {
                primary
            } else {
                let fallback = input_root.join(INPUT_FILE_NAME);
                if fallback.is_file() {
                    fallback
                } else {
                    return Ok(ToolResult::error(
                        "尚未找到 input.txt，当前没有可读的用户输入文件。",
                    ));
                }
            };

            match std::fs::read_to_string(&target) {
                Ok(content) => {
                    let bytes = content.len();
                    Ok(ToolResult::ok(json!({
                        "file": INPUT_FILE_NAME,
                        "path": target.display().to_string(),
                        "content": content,
                        "bytes": bytes,
                    })))
                }
                Err(e) => Ok(ToolResult::error(format!("读取 input.txt 失败：{e}"))),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::agent::ai::agent::core::context::ToolUseContext;
    use crate::contexts::agent::ai::agent::types::{AgentId, MessageId};

    #[tokio::test]
    async fn writes_and_reads_session_input_txt() {
        let dir = std::env::temp_dir().join(format!(
            "wb_read_user_input_test_{}",
            ulid::Ulid::new().to_string().to_lowercase()
        ));
        let path = write_user_input(&dir, "sess-1", "画一张白毛少女单人插画").unwrap();
        assert!(path.ends_with("sess-1\\input.txt") || path.ends_with("sess-1/input.txt"));
        assert!(dir.join("input.txt").is_file());

        let tool = ReadUserInputTool::new(dir.clone());
        let (ctx, _abort) = ToolUseContext::builder(AgentId::new(), PathBuf::new())
            .session_id("sess-1")
            .build();
        let res = tool
            .execute(ToolInvocation {
                id: MessageId::new(),
                input: json!({}),
                context: &ctx,
            })
            .await
            .unwrap();
        assert!(!res.is_error);
        assert_eq!(res.content["file"], "input.txt");
        assert_eq!(res.content["content"], "画一张白毛少女单人插画");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
