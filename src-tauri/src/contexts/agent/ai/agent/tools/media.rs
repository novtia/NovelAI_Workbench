//! `MediaDanbooru` 工具：复用工作台 `MediaService` 检索 Danbooru / AI TAG 标签建议、画师与作品预览。
//! 若站点返回 Cloudflare 质询（`CF_CHALLENGE:`），绝不尝试自动绕过，而是提示用户前往「媒体导航」手动完成验证。

use std::sync::{Arc, RwLock};

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::media::service::{MediaService, CF_CHALLENGE_PREFIX};

pub const TOOL_NAME: &str = "MediaDanbooru";

pub struct MediaDanbooruTool {
    spec: ToolSpec,
    media: Arc<MediaService>,
    app: Arc<RwLock<Option<AppHandle>>>,
}

impl MediaDanbooruTool {
    pub fn new(media: Arc<MediaService>, app: Arc<RwLock<Option<AppHandle>>>) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "调用工作台「媒体导航」服务检索 Danbooru / AI TAG 标签补全、搜索画师、获取画师代表作预览与按标签检索帖子，用于核对准确英文 tag 拼写与参考画师风格。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["suggest_tags", "search_artists", "artist_preview", "search_posts"],
                            "description": "suggest_tags 标签补全；search_artists 搜索画师；artist_preview 获取画师预览；search_posts 按标签查帖子。"
                        },
                        "site_id": {
                            "type": "string",
                            "description": "站点 ID，默认 \"danbooru\"（也可用 \"aitag\"）。"
                        },
                        "query": {
                            "type": "string",
                            "description": "标签关键词、画师名或帖子搜索串。"
                        },
                        "category": {
                            "type": "string",
                            "description": "标签分类过滤（all / general / artist / character / copyright），默认 all。"
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 20,
                            "description": "返回数量上限，默认 10。"
                        }
                    },
                    "required": ["action", "query"]
                }),
                read_only: true,
                concurrency_safe: true,
            },
            media,
            app,
        }
    }
}

impl Tool for MediaDanbooruTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        if !matches!(
            action,
            "suggest_tags" | "search_artists" | "artist_preview" | "search_posts"
        ) {
            return Err(AppError::Invalid(
                "MediaDanbooru: `action` 无效".into(),
            ));
        }
        let q = input.get("query").and_then(Value::as_str).unwrap_or("").trim();
        if q.is_empty() {
            return Err(AppError::Invalid("MediaDanbooru: `query` 不能为空".into()));
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let action = invocation
                .input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("suggest_tags");
            let site_id = invocation
                .input
                .get("site_id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("danbooru");
            let query = invocation
                .input
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let category = invocation
                .input
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("all");
            let limit = invocation
                .input
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(10)
                .clamp(1, 20);
            let app = self.app.read().ok().and_then(|g| g.clone());

            let res = match action {
                "suggest_tags" => {
                    self.media
                        .suggest_tags_with_app(app.as_ref(), site_id, query, category)
                        .await
                }
                "search_artists" => {
                    self.media
                        .search_artists_with_app(
                            app.as_ref(),
                            site_id,
                            query,
                            "",
                            "post_count",
                            "",
                            "",
                            None,
                            1,
                            limit,
                        )
                        .await
                }
                "artist_preview" => {
                    self.media
                        .get_artist_preview_with_app(app.as_ref(), site_id, query)
                        .await
                }
                "search_posts" => {
                    self.media
                        .search_posts_with_app(
                            app.as_ref(),
                            site_id,
                            query,
                            "",
                            1,
                            limit,
                            "score",
                            "all",
                            "all",
                            false,
                        )
                        .await
                }
                _ => return Ok(ToolResult::error("未知操作")),
            };

            match res {
                Ok(val) => Ok(ToolResult::ok(val)),
                Err(e) => {
                    let msg = e.to_string();
                    if msg.contains(CF_CHALLENGE_PREFIX) {
                        Ok(ToolResult::error(format!(
                            "站点 `{site_id}` 触发了 Cloudflare 人机验证，请先切换到左侧「媒体导航」页面手动完成验证后再试。"
                        )))
                    } else {
                        Ok(ToolResult::error(msg))
                    }
                }
            }
        })
    }
}
