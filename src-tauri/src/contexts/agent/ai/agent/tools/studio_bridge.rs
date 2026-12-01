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
use crate::contexts::agent::rollback::TurnOpRecorder;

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
    recorder: Option<TurnOpRecorder>,
}

impl StudioWorkspaceTool {
    pub fn new(rpc: Arc<StudioRpcRegistry>, recorder: Option<TurnOpRecorder>) -> Self {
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
                            "description": "写入主体正向提示词（固定死 Tag + 单幅英文自然语言画面，或多格漫画仅写纯几何切格布局句；推荐使用 `[[#分组名|提示词内容]]` 内联分组语法，并在修改时保留用户原有分组名；多格严禁在主体写逐格剧情行，且禁含单格差分动作 Tag、台词原文或 Text:）。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "写入全局负向提示词（未获用户明确要求修改全局 UC 时务必省略，严禁私自增删全局 UC 破坏画风锁定）。"
                        },
                        "characters": {
                            "type": "array",
                            "description": "完整替换角色提示词卡列表。每槽对应一个 Girl(f)/Boy(m)/Other(o) 实例，仅填该处差分 Tag、可见区分特征与可选英文文字句；坐标按画面真实物理距离与构图角度摆放（紧贴动作极近微错 0.03–0.10，分离才拉开；防重合只需 x 或 y 至少一轴不同，允许同 x 垂直对齐或同 y 水平对齐，严禁强行把 x 和 y 都错开）。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "prompt": {
                                        "type": "string",
                                        "description": "该槽差分 Tag + 可选英文文字句（禁写自然语言动作句或未入画外貌）。"
                                    },
                                    "uc": {
                                        "type": "string",
                                        "description": "角色级负向词（无边框槽或叠加图底图槽追加 border）。"
                                    },
                                    "x": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "y": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "gender": {
                                        "type": "string",
                                        "enum": ["f", "m", "o"],
                                        "description": "槽类型：f=Girl，m=Boy，o=Other（无人环境、道具、怪物/动物等非人物）。"
                                    },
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
                        "useCoords": {
                            "type": "boolean",
                            "description": "是否启用角色画布坐标定位（使用角色构图或多格漫画切格时设为 true）。"
                        }
                    },
                    "required": ["action"]
                }),
                read_only: false,
                concurrency_safe: false,
            },
            rpc,
            recorder,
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

    fn is_concurrency_safe(&self, input: &Value) -> bool {
        input.get("action").and_then(Value::as_str) == Some("get")
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let mut payload = invocation.input.clone();
            if let (Some(obj), Some(sid)) = (
                payload.as_object_mut(),
                invocation.context.session_id.as_deref(),
            ) {
                obj.insert("sessionId".into(), json!(sid));
            }
            match self.rpc.call(payload).await {
                Ok(mut val) => {
                    let action_str = invocation
                        .input
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if action_str == "update" {
                        if let Some(obj) = val.as_object_mut() {
                            let prev_form = obj.remove("previousForm");
                            let next_form = obj.remove("form");
                            let tab_id = obj
                                .get("tabId")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if let (Some(rec), Some(pf), Some(nf)) =
                                (&self.recorder, prev_form, next_form)
                            {
                                rec.record_ctx(
                                    invocation.context,
                                    TOOL_NAME,
                                    "studio_update",
                                    "更新生图室提示词与参数",
                                    Some(&json!({ "tabId": tab_id, "form": pf })),
                                    Some(&json!({ "tabId": tab_id, "form": nf })),
                                );
                            }
                        }
                    }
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
