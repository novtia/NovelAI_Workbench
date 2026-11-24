//! `StudioWorkspace` 工具：通过 Tauri 事件 + oneshot RPC 桥接读取/修改前端「生图室」表单状态或触发生图。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};

pub const TOOL_NAME: &str = "StudioWorkspace";

#[derive(Default)]
pub struct StudioRpcRegistry {
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    app: RwLock<Option<AppHandle>>,
}

impl StudioRpcRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        if let Ok(mut g) = self.app.write() {
            *g = Some(app);
        }
    }

    pub fn reply(&self, request_id: &str, result: Result<Value, String>) -> bool {
        let tx = self
            .pending
            .lock()
            .ok()
            .and_then(|mut g| g.remove(request_id));
        if let Some(tx) = tx {
            let _ = tx.send(result);
            true
        } else {
            false
        }
    }

    pub async fn call(&self, payload: Value) -> AppResult<Value> {
        let app = self
            .app
            .read()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| AppError::Other("前端窗口尚未就绪，无法访问生图室".into()))?;

        let req_id = ulid::Ulid::new().to_string().to_lowercase();
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = self.pending.lock() {
            g.insert(req_id.clone(), tx);
        }

        let mut evt = payload;
        if let Some(obj) = evt.as_object_mut() {
            obj.insert("requestId".into(), json!(req_id));
        }
        app.emit("agent://studio-rpc", evt)
            .map_err(|e| AppError::Other(format!("派发生图室指令失败：{e}")))?;

        let outcome = tokio::time::timeout(Duration::from_secs(10), rx).await;
        if let Ok(mut g) = self.pending.lock() {
            g.remove(&req_id);
        }
        match outcome {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(msg))) => Err(AppError::Invalid(msg)),
            Ok(Err(_)) => Err(AppError::Other("生图室响应通道已关闭".into())),
            Err(_) => Err(AppError::Other("等待生图室前端响应超时".into())),
        }
    }
}

pub struct StudioWorkspaceTool {
    spec: ToolSpec,
    rpc: Arc<StudioRpcRegistry>,
}

impl StudioWorkspaceTool {
    pub fn new(rpc: Arc<StudioRpcRegistry>) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "读取或修改画师串工作台「生图室」的实时表单（主体提示词、负面提示词、角色提示卡、模型/分辨率/步数/CFG/采样器/种子），或直接在生图室画布触发一次生图。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["get", "update", "generate"],
                            "description": "`get` 读取当前生图室表单；`update` 修改生图室表单字段；`generate` 触发当前生图室提交生图。"
                        },
                        "open_studio": {
                            "type": "boolean",
                            "description": "当 action 为 update/generate 时，是否切换或新建生图室标签并聚焦展示。默认 true。"
                        },
                        "prompt": {
                            "type": "string",
                            "description": "写入主体正向提示词。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "写入负向提示词。"
                        },
                        "characters": {
                            "type": "array",
                            "description": "完整替换角色提示词卡列表。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "prompt": { "type": "string" },
                                    "uc": { "type": "string" },
                                    "x": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "y": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "gender": { "type": "string", "enum": ["f", "m", "o"] },
                                    "enabled": { "type": "boolean" }
                                },
                                "required": ["prompt"]
                            }
                        },
                        "model": { "type": "string" },
                        "effort": { "type": "string", "enum": ["high", "medium"] },
                        "v5Mode": { "type": "string", "enum": ["anime", "furry"] },
                        "quality": { "type": "string", "enum": ["off", "official", "gallery"] },
                        "aspect": { "type": "string", "enum": ["port", "land", "square"] },
                        "preset": { "type": "string", "enum": ["Small", "Normal", "Large"] },
                        "width": { "type": "integer" },
                        "height": { "type": "integer" },
                        "sampler": { "type": "string" },
                        "steps": { "type": "integer" },
                        "scale": { "type": "number" },
                        "cfgRescale": { "type": "number" },
                        "seed": { "type": "integer" },
                        "nSamples": { "type": "integer", "minimum": 1, "maximum": 4 },
                        "useCoords": { "type": "boolean" }
                    },
                    "required": ["action"]
                }),
                read_only: false,
                concurrency_safe: false,
            },
            rpc,
        }
    }
}

impl Tool for StudioWorkspaceTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("");
        if !matches!(action, "get" | "update" | "generate") {
            return Err(AppError::Invalid(
                "StudioWorkspace: `action` 必须是 get / update / generate".into(),
            ));
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            match self.rpc.call(invocation.input.clone()).await {
                Ok(val) => {
                    let mut res = ToolResult::ok(val);
                    res.metadata = Some(json!({
                        "kind": "studio_workspace",
                        "action": invocation.input.get("action").cloned().unwrap_or(Value::Null),
                    }));
                    Ok(res)
                }
                Err(e) => Ok(ToolResult::error(e.to_string())),
            }
        })
    }
}
