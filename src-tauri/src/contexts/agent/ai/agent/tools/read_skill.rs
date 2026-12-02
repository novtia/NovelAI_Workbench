//! `ReadSkill` 工具：按需读取本地渐进式披露 Skill 的主指令（`SKILL.md`）或附属参考文档。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::agent::skills::SkillStore;

pub const TOOL_NAME: &str = "ReadSkill";

pub struct ReadSkillTool {
    spec: ToolSpec,
    skills: Arc<SkillStore>,
}

impl ReadSkillTool {
    pub fn new(skills: Arc<SkillStore>) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "按需读取本地渐进式披露 Skill：传入 skill_id 读取该技能的 SKILL.md 完整指令与可用附属参考文件清单；传入 resource_path 时进一步按需读取指定附属文档内容（如 references/xxx.md）。".into(),
                schema: json!({
                    "type": "object",
                    "required": ["skill_id"],
                    "properties": {
                        "skill_id": {
                            "type": "string",
                            "description": "要加载的技能 ID（来自系统提示词 <available_skills> 列表）。"
                        },
                        "resource_path": {
                            "type": "string",
                            "description": "可选：渐进式披露附属文件的相对路径（如 references/guide.md）；省略时读取主文件 SKILL.md 并列出可用附属文件。"
                        }
                    }
                }),
                read_only: true,
                concurrency_safe: true,
            },
            skills,
        }
    }
}

impl Tool for ReadSkillTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let skill_id = input
            .get("skill_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if skill_id.is_empty() {
            return Err(AppError::Invalid("ReadSkill: 需要提供 skill_id".into()));
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let skill_id = invocation
                .input
                .get("skill_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let resource_path = invocation
                .input
                .get("resource_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let detail = match self.skills.get_skill(skill_id) {
                Ok(d) => d,
                Err(e) => return Ok(ToolResult::error(e.to_string())),
            };

            if !detail.summary.enabled {
                return Ok(ToolResult::error(format!(
                    "Skill `{}` 当前已停用，无法加载。如需使用请先在设置 → Agent 设置 → Skills 中启用。",
                    detail.summary.id
                )));
            }

            if let Some(rel) = resource_path {
                match self.skills.read_resource(&detail.summary.id, rel) {
                    Ok(content) => Ok(ToolResult::ok(json!({
                        "skillId": detail.summary.id,
                        "resourcePath": rel,
                        "content": content,
                    }))),
                    Err(e) => Ok(ToolResult::error(e.to_string())),
                }
            } else {
                Ok(ToolResult::ok(json!({
                    "skillId": detail.summary.id,
                    "name": detail.summary.name,
                    "description": detail.summary.description,
                    "tags": detail.summary.tags,
                    "body": detail.body,
                    "resourceFiles": detail.summary.resource_files,
                    "note": if detail.summary.resource_files.is_empty() {
                        "该技能无额外附属文件。"
                    } else {
                        "如需进一步查阅某份附属资料，请调用 ReadSkill(skill_id, resource_path) 按需读取。"
                    }
                })))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::agent::ai::agent::core::context::ToolUseContext;
    use crate::contexts::agent::ai::agent::types::{AgentId, MessageId};
    use crate::contexts::agent::skills::SaveSkillInput;
    use tempfile::tempdir;

    #[tokio::test]
    async fn read_skill_progressive_disclosure_flow() {
        let dir = tempdir().unwrap();
        let store = Arc::new(SkillStore::new(dir.path().join("skills")));
        store
            .save_skill(&SaveSkillInput {
                id: "dialogue-polish".into(),
                name: "台词润色".into(),
                description: "将生硬台词改为自然口语".into(),
                enabled: true,
                always_on: false,
                tags: vec!["comic".into()],
                body: "# 润色流程\n先看 references/slang.md".into(),
            })
            .unwrap();
        store
            .save_resource("dialogue-polish", "references/slang.md", "口语词表：...")
            .unwrap();
        store
            .save_skill(&SaveSkillInput {
                id: "disabled-one".into(),
                name: "已停用".into(),
                description: "不应被加载".into(),
                enabled: false,
                always_on: false,
                tags: vec![],
                body: "hidden".into(),
            })
            .unwrap();

        let tool = ReadSkillTool::new(store);
        let ctx = ToolUseContext::builder(AgentId::new(), std::path::PathBuf::from("."))
            .build()
            .0;

        // Level 2: 读取主指令与附属文件清单
        let r1 = tool
            .execute(ToolInvocation {
                id: MessageId("1".into()),
                input: json!({ "skill_id": "dialogue-polish" }),
                context: ctx.as_ref(),
            })
            .await
            .unwrap();
        assert!(!r1.is_error);
        assert!(r1.content["body"].as_str().unwrap().contains("润色流程"));
        assert_eq!(r1.content["resourceFiles"][0], "references/slang.md");

        // Level 3: 按需读取附属文件
        let r2 = tool
            .execute(ToolInvocation {
                id: MessageId("2".into()),
                input: json!({ "skill_id": "dialogue-polish", "resource_path": "references/slang.md" }),
                context: ctx.as_ref(),
            })
            .await
            .unwrap();
        assert!(!r2.is_error);
        assert!(r2.content["content"].as_str().unwrap().contains("口语词表"));

        // 停用的 Skill 被拒绝
        let r3 = tool
            .execute(ToolInvocation {
                id: MessageId("3".into()),
                input: json!({ "skill_id": "disabled-one" }),
                context: ctx.as_ref(),
            })
            .await
            .unwrap();
        assert!(r3.is_error);
    }
}
