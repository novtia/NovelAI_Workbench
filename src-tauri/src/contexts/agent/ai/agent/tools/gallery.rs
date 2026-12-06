//! `GallerySearch` 工具：列出本地图库收藏夹、按画师或关键词检索作品并读取 NAI 元数据。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::settings::application::SettingsService;
use crate::util::to_client;

pub const TOOL_NAME: &str = "GallerySearch";

pub struct GallerySearchTool {
    spec: ToolSpec,
    gallery: Arc<GalleryService>,
    settings: Arc<SettingsService>,
}

impl GallerySearchTool {
    pub fn new(gallery: Arc<GalleryService>, settings: Arc<SettingsService>) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "查询本地图库：列出全部收藏夹、按收藏夹与画师/提示词关键词搜索作品，或读取某张作品的完整 NovelAI 提示词与生图参数。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["list_albums", "search_items", "get_artwork"],
                            "description": "list_albums 列出收藏夹；search_items 搜索作品；get_artwork 查看单张作品元数据。"
                        },
                        "album_id": {
                            "type": "string",
                            "description": "收藏夹 ID（search_items 必填；可先用 list_albums 获取）。"
                        },
                        "query": {
                            "type": "string",
                            "description": "按画师名、文件名或提示词子串过滤（不区分大小写）。"
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 50,
                            "description": "最多返回条数，默认 20。"
                        },
                        "artwork_id": {
                            "type": "string",
                            "description": "作品 ID（get_artwork 必填）。"
                        }
                    },
                    "required": ["action"]
                }),
                read_only: true,
                concurrency_safe: true,
            },
            gallery,
            settings,
        }
    }
}

impl Tool for GallerySearchTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        if !matches!(action, "list_albums" | "search_items" | "get_artwork") {
            return Err(AppError::Invalid(
                "GallerySearch: `action` 必须是 list_albums / search_items / get_artwork".into(),
            ));
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let action = invocation
                .input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("list_albums");

            match action {
                "list_albums" => match self.gallery.list_albums(false) {
                    Ok(albums) => {
                        let raw_ts = self
                            .settings
                            .value("gallery", "agentTestSetId")
                            .as_str()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let agent_test_set_id = if !raw_ts.is_empty()
                            && albums.iter().any(|a| a["id"].as_str() == Some(raw_ts.as_str()))
                        {
                            raw_ts
                        } else {
                            String::new()
                        };
                        Ok(ToolResult::ok(json!({
                            "count": albums.len(),
                            "agentTestSetId": agent_test_set_id,
                            "albums": albums,
                        })))
                    }
                    Err(e) => Ok(ToolResult::error(e.to_string())),
                },
                "search_items" => {
                    let album_id = invocation
                        .input
                        .get("album_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if album_id.is_empty() {
                        return Ok(ToolResult::error("search_items 需要提供 album_id"));
                    }
                    let q = invocation
                        .input
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    let limit = invocation
                        .input
                        .get("limit")
                        .and_then(Value::as_i64)
                        .unwrap_or(20)
                        .clamp(1, 50) as usize;

                    let items = match self.gallery.list_items(album_id, false, None, 0, "added_desc") {
                        Ok(list) => list,
                        Err(e) => return Ok(ToolResult::error(e.to_string())),
                    };
                    let mut matched = Vec::new();
                    for raw in items {
                        let it = to_client(raw);
                        if !q.is_empty() {
                            let tags_str = it["styleTags"]
                                .as_array()
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                })
                                .unwrap_or_default();
                            let hay = format!(
                                "{} {} {} {} {}",
                                it["name"].as_str().unwrap_or(""),
                                it["artistLine"].as_str().unwrap_or(""),
                                tags_str,
                                it["styleNote"].as_str().unwrap_or(""),
                                it["params"]["prompt"].as_str().unwrap_or("")
                            )
                            .to_ascii_lowercase();
                            if !hay.contains(&q) {
                                continue;
                            }
                        }
                        let raw_prompt = it["params"]["prompt"].as_str().unwrap_or("");
                        let prompt_preview: String = raw_prompt.chars().take(220).collect();
                        let prompt_trimmed = if raw_prompt.chars().count() > 220 {
                            format!("{prompt_preview}…")
                        } else {
                            prompt_preview
                        };
                        matched.push(json!({
                            "id": it["id"],
                            "name": it["name"],
                            "artistLine": it["artistLine"],
                            "styleTags": it["styleTags"],
                            "styleNote": it["styleNote"],
                            "width": it["width"],
                            "height": it["height"],
                            "promptPreview": prompt_trimmed,
                        }));
                        if matched.len() >= limit {
                            break;
                        }
                    }
                    Ok(ToolResult::ok(json!({
                        "albumId": album_id,
                        "count": matched.len(),
                        "items": matched,
                    })))
                }
                "get_artwork" => {
                    let artwork_id = invocation
                        .input
                        .get("artwork_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if artwork_id.is_empty() {
                        return Ok(ToolResult::error("get_artwork 需要提供 artwork_id"));
                    }
                    match self.gallery.get_item(artwork_id, false) {
                        Ok(Some(item)) => Ok(ToolResult::ok(to_client(item))),
                        Ok(None) => Ok(ToolResult::error("作品不存在")),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                _ => Ok(ToolResult::error("未知操作")),
            }
        })
    }
}
