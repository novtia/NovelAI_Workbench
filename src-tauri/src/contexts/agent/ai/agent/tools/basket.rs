//! `ArtistBasket` 工具：读取、添加、移除或清空画师串篮子，并按工作台设置格式化画师串。

use std::sync::{Arc, RwLock};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::settings::application::SettingsService;

pub const TOOL_NAME: &str = "ArtistBasket";

pub struct ArtistBasketTool {
    spec: ToolSpec,
    gallery: Arc<GalleryService>,
    settings: Arc<SettingsService>,
    app: Arc<RwLock<Option<AppHandle>>>,
}

impl ArtistBasketTool {
    pub fn new(
        gallery: Arc<GalleryService>,
        settings: Arc<SettingsService>,
        app: Arc<RwLock<Option<AppHandle>>>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "读取或管理工作台左下角的「画师串篮子」（支持查询当前画师列表与格式化串、批量添加画师、移除指定画师、清空篮子）。注意：仅在用户明确要求设计、搭配或管理画师串，或主动提及「篮子」时才调用；常规生图、写提示词或分镜任务不要调用本工具。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["get", "add", "remove", "clear"],
                            "description": "操作类型：get 查询、add 批量添加、remove 按 key 移除、clear 清空。"
                        },
                        "names": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "当 action 为 add 时传入的画师名列表（如 [\"ciloranko\", \"ask_(askzy)\"]，不需带 artist: 前缀）。"
                        },
                        "key": {
                            "type": "string",
                            "description": "当 action 为 remove 时传入的画师 key。"
                        }
                    },
                    "required": ["action"]
                }),
                read_only: false,
                concurrency_safe: false,
            },
            gallery,
            settings,
            app,
        }
    }

    fn format_chain(&self, artists: &[Value]) -> String {
        let sep = match self
            .settings
            .value("basket", "separator")
            .as_str()
            .unwrap_or("comma")
        {
            "newline" => "\n",
            "space" => " ",
            _ => ", ",
        };
        let u2s = self.settings.value_bool("basket", "underscoreToSpace", false);
        let esc = self.settings.value_bool("basket", "escapeParens", false);

        artists
            .iter()
            .filter_map(|a| a.get("name").and_then(Value::as_str))
            .map(|raw| {
                let mut s = raw.to_string();
                if u2s {
                    s = s.replace('_', " ");
                }
                if esc {
                    s = s.replace('(', "\\(").replace(')', "\\)");
                }
                format!("artist:{s}")
            })
            .collect::<Vec<_>>()
            .join(sep)
    }

    fn emit_sync(&self) {
        if let Ok(g) = self.app.read() {
            if let Some(app) = g.as_ref() {
                let _ = app.emit("agent://workbench-sync", json!({ "scope": "basket" }));
            }
        }
    }
}

impl Tool for ArtistBasketTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        if !matches!(action, "get" | "add" | "remove" | "clear") {
            return Err(AppError::Invalid(
                "ArtistBasket: `action` 必须是 get / add / remove / clear".into(),
            ));
        }
        Ok(())
    }

    fn is_concurrency_safe(&self, input: &Value) -> bool {
        input.get("action").and_then(Value::as_str) == Some("get")
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let action = invocation
                .input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("get");

            let artists = match action {
                "get" => self.gallery.basket(),
                "add" => {
                    let names = invocation
                        .input
                        .get("names")
                        .cloned()
                        .unwrap_or_else(|| json!([]));
                    let res = self.gallery.basket_add(&names);
                    if res.is_ok() {
                        self.emit_sync();
                    }
                    res
                }
                "remove" => {
                    let key = invocation
                        .input
                        .get("key")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let res = self.gallery.basket_remove(key);
                    if res.is_ok() {
                        self.emit_sync();
                    }
                    res
                }
                "clear" => {
                    let res = self.gallery.basket_clear();
                    if res.is_ok() {
                        self.emit_sync();
                    }
                    res
                }
                _ => return Ok(ToolResult::error("未知操作")),
            };

            match artists {
                Ok(list) => {
                    let formatted = self.format_chain(&list);
                    let keys: Vec<&str> = list
                        .iter()
                        .filter_map(|a| a.get("key").and_then(Value::as_str))
                        .collect();
                    Ok(ToolResult::ok(json!({
                        "count": list.len(),
                        "keys": keys,
                        "formatted": formatted,
                    })))
                }
                Err(e) => Ok(ToolResult::error(e.to_string())),
            }
        })
    }
}
