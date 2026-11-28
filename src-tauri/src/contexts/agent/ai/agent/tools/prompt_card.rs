//! `WritePromptCard` 工具：以结构化卡片形式输出 NovelAI Diffusion V5 提示词方案。
//!
//! 模型不再在回复正文里直接拼接大段 Markdown 提示词与 ASCII 文本，而是调用本工具
//! 写入结构化数据（形式、手法、ASCII 构图/分镜图、说明、主体 Prompt、全局 UC、
//! 角色槽与坐标、建议尺寸），由前端渲染为交互式卡片，支持一键替换到生图室、
//! 替换并生图或直接提交队列生图。

use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};

pub const TOOL_NAME: &str = "WritePromptCard";

const DEFAULT_CHAR_UC: &str = "bad anatomy, extra fingers, missing fingers, extra arms, bad hands, poorly drawn hands, bad proportions";

pub struct PromptCardTool {
    spec: ToolSpec,
}

impl Default for PromptCardTool {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptCardTool {
    pub fn new() -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "以结构化卡片形式交付 NovelAI Diffusion V5 提示词与构图/分镜方案。凡涉及输出、改写或设计生图提示词时，必须调用本工具写入结构化内容，严禁在普通文本回复里直接倾倒大段 Markdown 提示词或 ASCII 图。前端会自动将其渲染为可交互卡片，支持一键替换到生图室、替换并生图或直接生图。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "title": {
                            "type": "string",
                            "description": "卡片短标题（如「白毛少女单人插画」「第 1 页 · 门缝对峙」）。"
                        },
                        "mode": {
                            "type": "string",
                            "enum": ["illustration", "single_panel_comic", "multi_panel_comic"],
                            "description": "画面形式：illustration=单张插画/CG，single_panel_comic=单格漫画，multi_panel_comic=多格整页漫画。"
                        },
                        "layout_techniques": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "实际使用的切格或特殊手法（如 [\"矩形\"]、[\"矩形\", \"无边框\"]、[\"叠加图\"]；单图可省略；禁止写第几档/升档）。"
                        },
                        "layout_xml": {
                            "type": "string",
                            "description": "声明式可视化构图/分镜 XML 布局（替代字符画，由前端直接渲染为比例画布、分镜格与实时角色坐标锚点）。格式：<canvas ratio=\"2:3\" borderless=\"false\"><panel x=\"0\" y=\"0\" w=\"100\" h=\"100\" title=\"主画面\" style=\"normal\">中文简短画面说明</panel></canvas>。其中 x/y/w/h 为 0-100 百分比；style 可选 normal（矩形）/ overlay（上叠小图）/ borderless（无框）/ angled（斜切）/ tilted（倾斜上叠）。"
                        },
                        "ascii_layout": {
                            "type": "string",
                            "description": "可选兼容字段（优先使用 layout_xml，留空即可）。"
                        },
                        "notes": {
                            "type": "string",
                            "description": "1–3 句中文构图/分镜说明。"
                        },
                        "prompt": {
                            "type": "string",
                            "description": "主体正向 Prompt（纯英文内容，必须按固定顺序使用内联分组语法并用 `§` 分隔：`[[#画质画风|...]]§[[#画师串|...]]§[[#风格特效|...]]§[[#人物外貌|...]]§[[#环境场景|...]]§[[#漫画元件|...]]§[[#画面剧情|...]]`。画质词放最前，紧跟原样保留的生图室画师串，再接 3D/CG/作品渲染风等特殊效果；分组之间不要再写逗号，系统生图时会自动把 `§` 转为 `, `；禁含单格差分动作 Tag、台词原文或 Text:）。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "可选全局负向 Prompt。默认省略（直接沿用当前生图室的 UC，无需重复搬运或自填默认 UC）；仅当用户明确要求修改 UC 或需要专门覆盖时才填写。"
                        },
                        "characters": {
                            "type": "array",
                            "description": "角色槽列表（角色 1 ~ N）。严禁任意两个角色槽坐标重叠，彼此间距必须 ≥ 0.15；同格双人按画面左右/上下相对位置在同一格内错开 ≥ 0.15，不同格放在各自格位区域。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": {
                                        "type": "string",
                                        "description": "中文槽位说明（如「角色 1 · 女主 · 左上格偏右」或「角色 2 · 男主 · 左上格偏左」）。"
                                    },
                                    "gender": {
                                        "type": "string",
                                        "enum": ["f", "m", "o"],
                                        "description": "槽类型：f=Girl，m=Boy，o=Other（无人环境/道具/怪物等非人物）。"
                                    },
                                    "prompt": {
                                        "type": "string",
                                        "description": "该槽差分 Tag + 可选英文文字句（禁写自然语言动作句或未入画外貌）。"
                                    },
                                    "uc": {
                                        "type": "string",
                                        "description": "角色级负向词（留空默认填充角色基础 UC；无边框槽或叠加图底图槽请追加 border）。"
                                    },
                                    "x": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "y": { "type": "number", "minimum": 0, "maximum": 1 }
                                },
                                "required": ["prompt", "gender", "x", "y"]
                            }
                        },
                        "width": {
                            "type": "integer",
                            "minimum": 64,
                            "maximum": 2048,
                            "description": "可选覆盖分辨率宽（64 的倍数）。默认省略以沿用当前生图室参数，仅当用户明确要求改变画幅/尺寸时才填写。"
                        },
                        "height": {
                            "type": "integer",
                            "minimum": 64,
                            "maximum": 2048,
                            "description": "可选覆盖分辨率高（64 的倍数）。默认省略以沿用当前生图室参数，仅当用户明确要求改变画幅/尺寸时才填写。"
                        },
                        "use_coords": {
                            "type": "boolean",
                            "description": "是否启用角色画布坐标定位（有角色槽时默认 true）。"
                        }
                    },
                    "required": ["title", "mode", "layout_xml", "notes", "prompt"]
                }),
                read_only: true,
                concurrency_safe: true,
            },
        }
    }
}

impl Tool for PromptCardTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let title = input
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if title.is_empty() {
            return Err(AppError::Invalid("WritePromptCard: `title` 不能为空".into()));
        }
        let mode = input
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !matches!(
            mode,
            "illustration" | "single_panel_comic" | "multi_panel_comic"
        ) {
            return Err(AppError::Invalid(
                "WritePromptCard: `mode` 必须是 illustration / single_panel_comic / multi_panel_comic".into(),
            ));
        }
        let prompt = input
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if prompt.is_empty() {
            return Err(AppError::Invalid("WritePromptCard: `prompt` 不能为空".into()));
        }
        if let Some(arr) = input.get("characters").and_then(Value::as_array) {
            for (idx, c) in arr.iter().enumerate() {
                let cp = c
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if cp.is_empty() {
                    return Err(AppError::Invalid(format!(
                        "WritePromptCard: characters[{idx}].prompt 不能为空"
                    )));
                }
                if let Some(g) = c.get("gender").and_then(Value::as_str) {
                    if !matches!(g, "f" | "m" | "o") {
                        return Err(AppError::Invalid(format!(
                            "WritePromptCard: characters[{idx}].gender 必须是 f / m / o"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let inp = &invocation.input;
            let title = inp
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let mode = inp
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("illustration")
                .trim()
                .to_string();
            let layout_techniques: Vec<String> = inp
                .get("layout_techniques")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let layout_xml = inp
                .get("layout_xml")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let ascii_layout = inp
                .get("ascii_layout")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_end()
                .to_string();
            let notes = inp
                .get("notes")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let prompt = inp
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let uc: Option<String> = inp
                .get("uc")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let characters: Vec<Value> = inp
                .get("characters")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .enumerate()
                        .filter_map(|(i, c)| {
                            let cp = c.get("prompt").and_then(Value::as_str)?.trim();
                            if cp.is_empty() {
                                return None;
                            }
                            let gender = c
                                .get("gender")
                                .and_then(Value::as_str)
                                .filter(|g| matches!(*g, "f" | "m" | "o"))
                                .unwrap_or("f");
                            let label = c
                                .get("label")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("角色 {}", i + 1));
                            let cuc_raw = c.get("uc").and_then(Value::as_str).unwrap_or("").trim();
                            let cuc = if cuc_raw.is_empty() {
                                DEFAULT_CHAR_UC.to_string()
                            } else {
                                cuc_raw.to_string()
                            };
                            let x = c
                                .get("x")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.5)
                                .clamp(0.0, 1.0);
                            let y = c
                                .get("y")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.5)
                                .clamp(0.0, 1.0);
                            Some(json!({
                                "label": label,
                                "gender": gender,
                                "prompt": cp,
                                "uc": cuc,
                                "x": (x * 100.0).round() / 100.0,
                                "y": (y * 100.0).round() / 100.0,
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let use_coords = inp
                .get("use_coords")
                .and_then(Value::as_bool)
                .unwrap_or(!characters.is_empty());

            let width = inp
                .get("width")
                .and_then(Value::as_i64)
                .map(|w| ((w.clamp(64, 2048) + 32) / 64) * 64);
            let height = inp
                .get("height")
                .and_then(Value::as_i64)
                .map(|h| ((h.clamp(64, 2048) + 32) / 64) * 64);

            let mut payload = json!({
                "kind": "prompt_card",
                "title": title,
                "mode": mode,
                "layoutTechniques": layout_techniques,
                "layoutXml": layout_xml,
                "asciiLayout": ascii_layout,
                "notes": notes,
                "prompt": prompt,
                "characters": characters,
                "useCoords": use_coords,
                "inheritStudioUc": uc.is_none(),
                "inheritStudioParams": width.is_none() && height.is_none(),
            });
            if let Some(u) = uc {
                payload["uc"] = json!(u);
            }
            if let Some(w) = width {
                payload["width"] = json!(w);
            }
            if let Some(h) = height {
                payload["height"] = json!(h);
            }

            let mut res = ToolResult::ok(payload);
            res.metadata = Some(json!({
                "kind": "prompt_card",
                "title": title,
                "mode": mode,
            }));
            Ok(res)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::agent::ai::agent::core::context::ToolUseContext;
    use crate::contexts::agent::ai::agent::types::{AgentId, MessageId};
    use std::path::PathBuf;

    #[tokio::test]
    async fn normalizes_prompt_card_and_fills_default_uc() {
        let tool = PromptCardTool::new();
        let input = json!({
            "title": "月下白毛少女",
            "mode": "illustration",
            "layout_xml": "<canvas ratio=\"2:3\"><panel x=\"0\" y=\"0\" w=\"100\" h=\"100\" title=\"月下立绘\">女主居中立绘</panel></canvas>",
            "notes": "单张插画居中构图。",
            "prompt": "1girl, white hair, red eyes, night, moon, best quality, a girl standing under moonlight.",
            "characters": [
                {
                    "label": "角色 1 · 女主 · 居中",
                    "gender": "f",
                    "prompt": "girl, standing, looking at viewer",
                    "x": 0.5,
                    "y": 0.5
                }
            ],
            "width": 832,
            "height": 1216
        });
        tool.validate(&input).unwrap();
        let (ctx, _abort) = ToolUseContext::builder(AgentId::new(), PathBuf::new()).build();
        let res = tool
            .execute(ToolInvocation {
                id: MessageId::new(),
                input,
                context: &ctx,
            })
            .await
            .unwrap();
        assert!(!res.is_error);
        assert_eq!(res.content["kind"], "prompt_card");
        assert_eq!(res.content["mode"], "illustration");
        assert_eq!(res.content["useCoords"], true);
        assert_eq!(res.content["inheritStudioUc"], true);
        assert!(res.content.get("uc").is_none());
        assert_eq!(res.content["characters"][0]["gender"], "f");
        assert!(res.content["characters"][0]["uc"]
            .as_str()
            .unwrap()
            .contains("bad anatomy"));
    }
}
