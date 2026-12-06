//! `ArtistTags` 工具：查询/按画风检索/写入单画师风格标签与自然语言描述，并可启动/查询/取消后台 10 并发自动视觉打标。

use std::sync::{Arc, RwLock};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::artist_tagger::{ArtistTagger, StartTaggingRequest, DEFAULT_CONCURRENCY};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::gallery::application::GalleryService;

pub const TOOL_NAME: &str = "ArtistTags";

pub struct ArtistTagsTool {
    spec: ToolSpec,
    gallery: Arc<GalleryService>,
    tagger: Arc<ArtistTagger>,
    app: Arc<RwLock<Option<AppHandle>>>,
}

impl ArtistTagsTool {
    pub fn new(
        gallery: Arc<GalleryService>,
        tagger: Arc<ArtistTagger>,
        app: Arc<RwLock<Option<AppHandle>>>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "管理与检索「单画师」库的风格标签（styleTags）与自然语言画风描述（styleNote），并支持一键启动后台 10 并发视觉模型自动给所有单画师打标。适合：按画风（如厚涂、人物脸部国风、柔光）筛选推荐画师、查看打标覆盖率、手动更新画师标签、以及启动/查询/停止后台批量打标任务。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["list", "search", "get", "set", "start_batch", "status", "cancel"],
                            "description": "list 查看单画师列表与打标统计；search 按画风标签或自然语言关键词检索画师；get 查看单个画师标签；set 写入/更新一个或多个画师的标签与描述；start_batch 启动后台多线程（默认10并发）视觉打标；status 查询打标进度；cancel 取消正在运行的打标任务。"
                        },
                        "filter": {
                            "type": "string",
                            "enum": ["all", "tagged", "untagged"],
                            "description": "list 时的过滤条件，默认 all。"
                        },
                        "query": {
                            "type": "string",
                            "description": "search 时的自然语言或标签关键词（可用空格分隔多个关键词，如 \"厚涂 人物脸部国风\"）。"
                        },
                        "tags": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "search 时用于匹配的风格标签列表；或 set 单个画师时要写入的标签数组。"
                        },
                        "artist": {
                            "type": "string",
                            "description": "get 或 set 单个画师时的画师名（无需带 artist: 前缀）。"
                        },
                        "note": {
                            "type": "string",
                            "description": "set 单个画师时的自然语言画风描述。"
                        },
                        "merge": {
                            "type": "boolean",
                            "description": "set 时是否与已有标签合并（true 追加，false 覆盖，默认 false）。"
                        },
                        "items": {
                            "type": "array",
                            "description": "set 批量更新多位画师：每项为 { artist, tags, note }。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "artist": { "type": "string" },
                                    "tags": { "type": "array", "items": { "type": "string" } },
                                    "note": { "type": "string" }
                                },
                                "required": ["artist"]
                            }
                        },
                        "mode": {
                            "type": "string",
                            "enum": ["missing", "all", "selected"],
                            "description": "start_batch 的打标范围：missing 仅打未打标画师（默认，断点续跑）；all 全量重打；selected 仅重打 artists 指定的画师。"
                        },
                        "artists": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "start_batch 且 mode=\"selected\" 时指定的画师名列表。"
                        },
                        "concurrency": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 20,
                            "description": "start_batch 的后台并发数，默认 10。"
                        },
                        "custom_instruction": {
                            "type": "string",
                            "description": "start_batch 时可选的附加打标要求（如「重点关注脸部画风、上色技法与光影」）。"
                        },
                        "offset": {
                            "type": "integer",
                            "minimum": 0,
                            "description": "list 分页偏移，默认 0。"
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 100,
                            "description": "list / search 最多返回条数，默认 30。"
                        }
                    },
                    "required": ["action"]
                }),
                read_only: false,
                concurrency_safe: true,
            },
            gallery,
            tagger,
            app,
        }
    }

    fn emit_gallery_sync(&self) {
        if let Ok(g) = self.app.read() {
            if let Some(app) = g.as_ref() {
                let _ = app.emit("agent://workbench-sync", json!({ "scope": "gallery" }));
            }
        }
    }
}

impl Tool for ArtistTagsTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        if !matches!(
            action,
            "list" | "search" | "get" | "set" | "start_batch" | "status" | "cancel"
        ) {
            return Err(AppError::Invalid(
                "ArtistTags: `action` 必须是 list / search / get / set / start_batch / status / cancel".into(),
            ));
        }
        Ok(())
    }

    fn is_concurrency_safe(&self, input: &Value) -> bool {
        matches!(
            input.get("action").and_then(Value::as_str),
            Some("list" | "search" | "get" | "status")
        )
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let input = &invocation.input;
            let action = input.get("action").and_then(Value::as_str).unwrap_or("list");

            match action {
                "list" => {
                    let targets = match self.tagger.list_targets() {
                        Ok(t) => t,
                        Err(e) => return Ok(ToolResult::error(e.to_string())),
                    };
                    let total = targets.len();
                    let tagged_count = targets.iter().filter(|t| t.is_tagged).count();
                    let untagged_count = total.saturating_sub(tagged_count);

                    let filter = input.get("filter").and_then(Value::as_str).unwrap_or("all");
                    let offset = input.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let limit = input
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize;

                    let filtered: Vec<Value> = targets
                        .into_iter()
                        .filter(|t| match filter {
                            "tagged" => t.is_tagged,
                            "untagged" => !t.is_tagged,
                            _ => true,
                        })
                        .skip(offset)
                        .take(limit)
                        .map(|t| {
                            json!({
                                "artist": t.name,
                                "key": t.key,
                                "artworkId": t.artwork_id,
                                "isTagged": t.is_tagged,
                                "styleTags": t.style_tags,
                                "styleNote": t.style_note,
                            })
                        })
                        .collect();

                    Ok(ToolResult::ok(json!({
                        "total": total,
                        "tagged": tagged_count,
                        "untagged": untagged_count,
                        "filter": filter,
                        "offset": offset,
                        "returned": filtered.len(),
                        "artists": filtered,
                    })))
                }
                "search" => {
                    let targets = match self.tagger.list_targets() {
                        Ok(t) => t,
                        Err(e) => return Ok(ToolResult::error(e.to_string())),
                    };
                    let mut terms: Vec<String> = Vec::new();
                    if let Some(q) = input.get("query").and_then(Value::as_str) {
                        for part in q.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、' | ';' | '；')) {
                            let s = part.trim().to_lowercase();
                            if !s.is_empty() && !terms.contains(&s) {
                                terms.push(s);
                            }
                        }
                    }
                    if let Some(arr) = input.get("tags").and_then(Value::as_array) {
                        for v in arr {
                            if let Some(s) = v.as_str() {
                                let clean = s.trim().to_lowercase();
                                if !clean.is_empty() && !terms.contains(&clean) {
                                    terms.push(clean);
                                }
                            }
                        }
                    }
                    let limit = input
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize;

                    let mut scored: Vec<(usize, Value)> = Vec::new();
                    for t in targets {
                        if !t.is_tagged && !terms.is_empty() {
                            continue;
                        }
                        let tags_lower: Vec<String> =
                            t.style_tags.iter().map(|s| s.to_lowercase()).collect();
                        let hay = format!(
                            "{} {} {}",
                            t.name.to_lowercase(),
                            tags_lower.join(" "),
                            t.style_note.to_lowercase()
                        );
                        let score = if terms.is_empty() {
                            if t.is_tagged { 1 } else { 0 }
                        } else {
                            let mut s = 0usize;
                            for term in &terms {
                                if tags_lower.iter().any(|tg| tg == term) {
                                    s += 4;
                                } else if tags_lower.iter().any(|tg| tg.contains(term)) {
                                    s += 2;
                                } else if hay.contains(term) {
                                    s += 1;
                                }
                            }
                            s
                        };
                        if score > 0 {
                            scored.push((
                                score,
                                json!({
                                    "artist": t.name,
                                    "key": t.key,
                                    "artworkId": t.artwork_id,
                                    "score": score,
                                    "styleTags": t.style_tags,
                                    "styleNote": t.style_note,
                                }),
                            ));
                        }
                    }
                    scored.sort_by(|a, b| b.0.cmp(&a.0));
                    let matched: Vec<Value> = scored.into_iter().take(limit).map(|(_, v)| v).collect();
                    Ok(ToolResult::ok(json!({
                        "terms": terms,
                        "count": matched.len(),
                        "artists": matched,
                    })))
                }
                "get" => {
                    let artist = input
                        .get("artist")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if artist.is_empty() {
                        return Ok(ToolResult::error("get 需要提供 artist 参数"));
                    }
                    match self.gallery.get_artist_profile(artist) {
                        Ok(Some(profile)) => Ok(ToolResult::ok(profile)),
                        Ok(None) => Ok(ToolResult::ok(json!({
                            "artist": artist,
                            "tags": [],
                            "note": "",
                            "isTagged": false,
                        }))),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "set" => {
                    let merge = input.get("merge").and_then(Value::as_bool).unwrap_or(false);
                    let mut saved = Vec::new();
                    if let Some(items) = input.get("items").and_then(Value::as_array) {
                        for entry in items {
                            let artist = entry
                                .get("artist")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim();
                            if artist.is_empty() {
                                continue;
                            }
                            let mut tags: Vec<String> = entry
                                .get("tags")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_default();
                            let mut note = entry
                                .get("note")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            if merge {
                                if let Ok(Some(existing)) = self.gallery.get_artist_profile(artist) {
                                    let mut combined: Vec<String> = existing["tags"]
                                        .as_array()
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(Value::as_str)
                                                .map(str::to_string)
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    combined.extend(tags);
                                    tags = combined;
                                    if note.is_none() {
                                        note = existing["note"].as_str().map(str::to_string);
                                    }
                                }
                            }
                            match self.gallery.set_artist_profile(
                                artist,
                                tags,
                                note.as_deref().unwrap_or(""),
                                "",
                            ) {
                                Ok(p) => saved.push(p),
                                Err(e) => return Ok(ToolResult::error(e.to_string())),
                            }
                        }
                    } else {
                        let artist = input
                            .get("artist")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if artist.is_empty() {
                            return Ok(ToolResult::error("set 需要提供 artist 或 items"));
                        }
                        let mut tags: Vec<String> = input
                            .get("tags")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut note = input
                            .get("note")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        if merge {
                            if let Ok(Some(existing)) = self.gallery.get_artist_profile(artist) {
                                let mut combined: Vec<String> = existing["tags"]
                                    .as_array()
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(Value::as_str)
                                            .map(str::to_string)
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                combined.extend(tags);
                                tags = combined;
                                if note.is_none() {
                                    note = existing["note"].as_str().map(str::to_string);
                                }
                            }
                        }
                        match self.gallery.set_artist_profile(
                            artist,
                            tags,
                            note.as_deref().unwrap_or(""),
                            "",
                        ) {
                            Ok(p) => saved.push(p),
                            Err(e) => return Ok(ToolResult::error(e.to_string())),
                        }
                    }
                    self.emit_gallery_sync();
                    Ok(ToolResult::ok(json!({
                        "updated": saved.len(),
                        "profiles": saved,
                    })))
                }
                "start_batch" => {
                    let req = StartTaggingRequest {
                        mode: input
                            .get("mode")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        artists: input
                            .get("artists")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        concurrency: input
                            .get("concurrency")
                            .and_then(Value::as_u64)
                            .map(|n| n as usize)
                            .or(Some(DEFAULT_CONCURRENCY)),
                        custom_instruction: input
                            .get("custom_instruction")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        session_id: invocation.context.session_id.clone(),
                    };
                    match self.tagger.start(req) {
                        Ok(status) => Ok(ToolResult::ok(json!({
                            "message": if status.total == 0 {
                                "没有需要打标的画师（可能已全部打标完成，如需重打请指定 mode=\"all\"）。".to_string()
                            } else {
                                format!(
                                    "已启动后台单画师自动打标任务：共 {} 位画师，{} 并发（每张图独立任务），使用模型 {}。前端顶部栏会实时显示进度并即时刷新标签。",
                                    status.total, status.concurrency, status.model
                                )
                            },
                            "status": status,
                        }))),
                        Err(e) => Ok(ToolResult::error(e.to_string())),
                    }
                }
                "status" => {
                    let st = self.tagger.status();
                    Ok(ToolResult::ok(json!(st)))
                }
                "cancel" => {
                    let st = self.tagger.cancel();
                    Ok(ToolResult::ok(json!({
                        "message": "已发送取消信号，正在中止剩余打标任务。",
                        "status": st,
                    })))
                }
                _ => Ok(ToolResult::error("未知操作")),
            }
        })
    }
}
