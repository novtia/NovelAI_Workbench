//! 本地 MCP Streamable HTTP 服务端（供 Antigravity 等外部 MCP 客户端连接画师串工作台）。
//!
//! 监听 `127.0.0.1:19876`（可通过环境变量 `WORKBENCH_MCP_PORT` 覆盖），实现 MCP 2025-03-26
//! Streamable HTTP 传输协议（`POST /mcp` JSON-RPC 2.0），直接复用工作台内置的
//! `NovelAI`、`StudioWorkspace`、`ArtistBasket`、`ArtistTags`、`GallerySearch` 等工具，
//! 并将生成结果图以 MCP `image` 多模态块 + 本地 `filePath` 一并返回。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use base64::Engine as _;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::app::Services;
use crate::contexts::agent::ai::agent::config::prompts::{
    self, BubblePromptMode, CreativeMode,
};
use crate::contexts::agent::ai::agent::core::context::ToolUseContext;
use crate::contexts::agent::ai::agent::tools::{
    resolved_tool_description, resolved_tool_schema, ToolInvocation,
};
use crate::contexts::agent::ai::agent::types::{AgentId, MessageId};
use crate::kernel::logger::LogLevel;

/// MCP 服务端当前激活的创作模式（默认 `CreativeMode::Default`，可通过 `CreativeMode` 工具切换）。
static MCP_CREATIVE_MODE: Lazy<RwLock<CreativeMode>> =
    Lazy::new(|| RwLock::new(CreativeMode::Default));

fn current_mcp_mode() -> CreativeMode {
    MCP_CREATIVE_MODE
        .read()
        .map(|g| *g)
        .unwrap_or(CreativeMode::Default)
}

fn set_mcp_mode(mode: CreativeMode) {
    if let Ok(mut g) = MCP_CREATIVE_MODE.write() {
        *g = mode;
    }
}

fn resolve_bubble_mode(services: &Services) -> BubblePromptMode {
    BubblePromptMode::from_setting(
        services
            .settings
            .value("comic", "bubbleMode")
            .as_str()
            .unwrap_or("nai_bubble"),
    )
}

fn parse_creative_mode_strict(raw: &str) -> Option<CreativeMode> {
    match raw.trim() {
        "default" => Some(CreativeMode::Default),
        "comic" => Some(CreativeMode::Comic),
        "single_panel_comic" => Some(CreativeMode::SinglePanelComic),
        _ => None,
    }
}

fn available_modes_json() -> Value {
    json!([
        {
            "id": CreativeMode::Default.as_key(),
            "name": "默认模式",
            "description": prompts::DEFAULT_WHEN_TO_USE
        },
        {
            "id": CreativeMode::Comic.as_key(),
            "name": "漫画模式",
            "description": prompts::COMIC_WHEN_TO_USE
        },
        {
            "id": CreativeMode::SinglePanelComic.as_key(),
            "name": "单分镜漫画",
            "description": prompts::SINGLE_PANEL_COMIC_WHEN_TO_USE
        }
    ])
}

pub const DEFAULT_MCP_PORT: u16 = 19876;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const SERVER_NAME: &str = "workbench-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 对外暴露的工作台内置工具白名单（屏蔽仅限内置前端 UI 交互的工具）。
const EXPOSED_TOOLS: &[&str] = &[
    "NovelAI",
    "NovelAIInpaint",
    "StudioWorkspace",
    "ArtistBasket",
    "ArtistTags",
    "GallerySearch",
    "GalleryProject",
    "MediaDanbooru",
    "ReadImage",
    "ComicTypeset",
    "ImageOverlay",
];

pub fn resolve_port() -> u16 {
    std::env::var("WORKBENCH_MCP_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_MCP_PORT)
}

/// 在 Tauri 后台 Tokio 运行时启动本地 MCP Streamable HTTP 服务端。
pub fn start(services: Arc<Services>) {
    let port = resolve_port();
    tauri::async_runtime::spawn(async move {
        let addr = format!("127.0.0.1:{port}");
        match TcpListener::bind(&addr).await {
            Ok(listener) => {
                services.logger.log(
                    LogLevel::Info,
                    "mcp",
                    "listening",
                    Some(json!({ "url": format!("http://{addr}/mcp") })),
                );
                loop {
                    match listener.accept().await {
                        Ok((stream, _peer)) => {
                            let svc = services.clone();
                            tokio::spawn(async move {
                                handle_connection(stream, svc).await;
                            });
                        }
                        Err(e) => {
                            services.logger.log(
                                LogLevel::Warn,
                                "mcp",
                                "accept_error",
                                Some(json!({ "error": e.to_string() })),
                            );
                        }
                    }
                }
            }
            Err(e) => {
                services.logger.log(
                    LogLevel::Warn,
                    "mcp",
                    "bind_failed",
                    Some(json!({ "addr": addr, "error": e.to_string() })),
                );
            }
        }
    });
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_http_request<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
) -> Result<Option<HttpRequest>, String> {
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .await
        .map_err(|e| format!("read request line: {e}"))?;
    if n == 0 {
        return Ok(None);
    }

    let trimmed = request_line.trim_end_matches(['\r', '\n']);
    let mut parts = trimmed.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing HTTP method".to_string())?
        .to_uppercase();
    let raw_target = parts
        .next()
        .ok_or_else(|| "missing HTTP target".to_string())?;
    let path = raw_target.split('?').next().unwrap_or(raw_target).to_string();

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("read header: {e}"))?;
        if n == 0 {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false);

    let body = if is_chunked {
        read_chunked_body(reader).await?
    } else if let Some(len_str) = headers.get("content-length") {
        let len: usize = len_str
            .parse()
            .map_err(|_| "invalid Content-Length".to_string())?;
        if len > MAX_BODY_BYTES {
            return Err("request body too large".to_string());
        }
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .await
            .map_err(|e| format!("read body: {e}"))?;
        buf
    } else {
        Vec::new()
    };

    Ok(Some(HttpRequest {
        method,
        path,
        headers,
        body,
    }))
}

async fn read_chunked_body<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        let n = reader
            .read_line(&mut size_line)
            .await
            .map_err(|e| format!("read chunk size: {e}"))?;
        if n == 0 {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid chunk size: {hex}"))?;
        if size == 0 {
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer).await;
            break;
        }
        if out.len().saturating_add(size) > MAX_BODY_BYTES {
            return Err("chunked body too large".to_string());
        }
        let mut chunk = vec![0u8; size];
        reader
            .read_exact(&mut chunk)
            .await
            .map_err(|e| format!("read chunk data: {e}"))?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .await
            .map_err(|e| format!("read chunk crlf: {e}"))?;
    }
    Ok(out)
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    extra_headers: &[(&str, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version\r\n\
         Access-Control-Expose-Headers: Mcp-Session-Id\r\n\
         Connection: close\r\n",
        body.len()
    );
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");

    stream.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

async fn handle_connection(stream: TcpStream, services: Arc<Services>) {
    let mut reader = BufReader::new(stream);
    let req = match read_http_request(&mut reader).await {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(msg) => {
            let mut stream = reader.into_inner();
            let body = json!({ "error": msg }).to_string();
            let _ = write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some("application/json"),
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
    };
    let mut stream = reader.into_inner();

    if req.method == "OPTIONS" {
        let _ = write_http_response(&mut stream, 204, "No Content", None, &[], b"").await;
        return;
    }

    if req.method == "GET" && req.path == "/health" {
        let body = json!({
            "ok": true,
            "server": SERVER_NAME,
            "version": SERVER_VERSION,
            "port": resolve_port(),
        })
        .to_string();
        let _ = write_http_response(
            &mut stream,
            200,
            "OK",
            Some("application/json"),
            &[],
            body.as_bytes(),
        )
        .await;
        return;
    }

    if req.path != "/mcp" && req.path != "/" {
        let body = json!({ "error": "Not Found" }).to_string();
        let _ = write_http_response(
            &mut stream,
            404,
            "Not Found",
            Some("application/json"),
            &[],
            body.as_bytes(),
        )
        .await;
        return;
    }

    match req.method.as_str() {
        "GET" => {
            let _ = write_http_response(
                &mut stream,
                405,
                "Method Not Allowed",
                Some("application/json"),
                &[("Allow", "POST, DELETE, OPTIONS".to_string())],
                br#"{"error":"SSE stream not supported; use POST /mcp"}"#,
            )
            .await;
        }
        "DELETE" => {
            let _ = write_http_response(&mut stream, 200, "OK", None, &[], b"").await;
        }
        "POST" => {
            let incoming_session = req.headers.get("mcp-session-id").cloned();
            let parsed: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    let err = jsonrpc_error(Value::Null, -32700, format!("Parse error: {e}"));
                    let body = err.to_string();
                    let _ = write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        Some("application/json"),
                        &[],
                        body.as_bytes(),
                    )
                    .await;
                    return;
                }
            };

            let (resp_opt, session_id) =
                dispatch_jsonrpc(parsed, incoming_session, services).await;

            let mut extra_headers = Vec::new();
            if let Some(sid) = session_id {
                extra_headers.push(("Mcp-Session-Id", sid));
            }

            match resp_opt {
                Some(resp) => {
                    let body = resp.to_string();
                    let _ = write_http_response(
                        &mut stream,
                        200,
                        "OK",
                        Some("application/json"),
                        &extra_headers,
                        body.as_bytes(),
                    )
                    .await;
                }
                None => {
                    let _ = write_http_response(
                        &mut stream,
                        202,
                        "Accepted",
                        None,
                        &extra_headers,
                        b"",
                    )
                    .await;
                }
            }
        }
        _ => {
            let _ = write_http_response(
                &mut stream,
                405,
                "Method Not Allowed",
                None,
                &[("Allow", "POST, DELETE, OPTIONS".to_string())],
                b"",
            )
            .await;
        }
    }
}

async fn dispatch_jsonrpc(
    payload: Value,
    incoming_session: Option<String>,
    services: Arc<Services>,
) -> (Option<Value>, Option<String>) {
    if let Value::Array(items) = payload {
        let mut responses = Vec::new();
        let mut session_id = incoming_session;
        for item in items {
            let (res, sid) = handle_single_rpc(item, session_id.clone(), services.clone()).await;
            if sid.is_some() {
                session_id = sid;
            }
            if let Some(r) = res {
                responses.push(r);
            }
        }
        if responses.is_empty() {
            (None, session_id)
        } else {
            (Some(Value::Array(responses)), session_id)
        }
    } else {
        handle_single_rpc(payload, incoming_session, services).await
    }
}

async fn handle_single_rpc(
    msg: Value,
    incoming_session: Option<String>,
    services: Arc<Services>,
) -> (Option<Value>, Option<String>) {
    let id = msg.get("id").cloned();
    let method = match msg.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => {
            return (
                id.map(|i| jsonrpc_error(i, -32600, "Invalid Request: missing method")),
                incoming_session,
            );
        }
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC Notification（无 id）：不返回响应体
    if id.is_none() {
        return (None, incoming_session);
    }
    let id = id.unwrap();

    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-03-26");
            let session_id = incoming_session
                .unwrap_or_else(|| format!("wb-{}", ulid::Ulid::new().to_string().to_lowercase()));
            let result = json!({
                "protocolVersion": client_ver,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    },
                    "prompts": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                }
            });
            (Some(jsonrpc_ok(id, result)), Some(session_id))
        }
        "ping" => (Some(jsonrpc_ok(id, json!({}))), incoming_session),
        "prompts/list" => {
            let prompts_list = list_mcp_prompts();
            (
                Some(jsonrpc_ok(id, json!({ "prompts": prompts_list }))),
                incoming_session,
            )
        }
        "prompts/get" => {
            let name = match params.get("name").and_then(Value::as_str) {
                Some(n) => n,
                None => {
                    return (
                        Some(jsonrpc_error(id, -32602, "Missing prompt name")),
                        incoming_session,
                    );
                }
            };
            let prompt_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match get_mcp_prompt(name, &prompt_args, &services) {
                Some(res) => (Some(jsonrpc_ok(id, res)), incoming_session),
                None => (
                    Some(jsonrpc_error(
                        id,
                        -32602,
                        format!("Unknown prompt: {name} (expected: default | comic | single_panel_comic)"),
                    )),
                    incoming_session,
                ),
            }
        }
        "tools/list" => {
            let tools = list_mcp_tools(&services);
            (Some(jsonrpc_ok(id, json!({ "tools": tools }))), incoming_session)
        }
        "tools/call" => {
            let name = match params.get("name").and_then(Value::as_str) {
                Some(n) => n,
                None => {
                    return (
                        Some(jsonrpc_error(id, -32602, "Missing tool name")),
                        incoming_session,
                    );
                }
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let result = call_mcp_tool(name, arguments, &services).await;
            (Some(jsonrpc_ok(id, result)), incoming_session)
        }
        _ => (
            Some(jsonrpc_error(id, -32601, format!("Method not found: {method}"))),
            incoming_session,
        ),
    }
}

fn render_stage_spec(
    mode: CreativeMode,
    bubble_mode: BubblePromptMode,
    stage: &str,
) -> Result<(String, &'static str), String> {
    match stage.trim() {
        "" | "prompt_and_generate" => {
            let gen = prompts::stage_prompt_prompt_and_gen(mode, bubble_mode);
            let prohibitions = prompts::first_user_prohibitions_for(mode, bubble_mode);
            Ok((format!("{gen}\n\n{prohibitions}"), "prompt_and_generate"))
        }
        "visual_repair" => Ok((
            format!(
                "{}\n\n{}",
                prompts::stage_prompt_visual_repair(),
                prompts::image_review_reminder()
            ),
            "visual_repair",
        )),
        "typeset" => Ok((prompts::stage_prompt_typeset(bubble_mode), "typeset")),
        "full" => {
            let full = prompts::prompt_for_mode(mode, bubble_mode);
            let prohibitions = prompts::first_user_prohibitions_for(mode, bubble_mode);
            Ok((format!("{full}\n\n{prohibitions}"), "full"))
        }
        other => Err(format!(
            "无效的 stage `{other}`，仅支持：prompt_and_generate / visual_repair / typeset / full"
        )),
    }
}

fn next_stages_for_mode(mode: CreativeMode) -> Value {
    if mode.uses_comic_bubbles() {
        json!(["visual_repair", "typeset"])
    } else {
        json!(["visual_repair"])
    }
}

fn list_mcp_prompts() -> Vec<Value> {
    let stage_arg = json!({
        "name": "stage",
        "description": "渐进式披露阶段：prompt_and_generate（默认，写词与出图）/ visual_repair（审图与局部精修）/ typeset（漫画气泡与中文嵌字）/ full（完整规范）",
        "required": false
    });
    vec![
        json!({
            "name": CreativeMode::Default.as_key(),
            "description": prompts::DEFAULT_WHEN_TO_USE,
            "arguments": [stage_arg.clone()]
        }),
        json!({
            "name": CreativeMode::Comic.as_key(),
            "description": prompts::COMIC_WHEN_TO_USE,
            "arguments": [stage_arg.clone()]
        }),
        json!({
            "name": CreativeMode::SinglePanelComic.as_key(),
            "description": prompts::SINGLE_PANEL_COMIC_WHEN_TO_USE,
            "arguments": [stage_arg]
        }),
    ]
}

fn get_mcp_prompt(name: &str, arguments: &Value, services: &Services) -> Option<Value> {
    let mode = parse_creative_mode_strict(name)?;
    let bubble_mode = resolve_bubble_mode(services);
    let stage = arguments
        .get("stage")
        .and_then(Value::as_str)
        .unwrap_or("prompt_and_generate");
    let (spec, _) = render_stage_spec(mode, bubble_mode, stage).ok()?;
    Some(json!({
        "description": mode.display_name(),
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": spec
                }
            }
        ]
    }))
}

fn list_mcp_tools(services: &Services) -> Vec<Value> {
    let mut out = vec![
        json!({
            "name": "WorkbenchStatus",
            "description": "查询画师串工作台当前运行状态：当前创作模式（default/comic/single_panel_comic）、NovelAI 账号可用状态、画师串篮子内容、最近 5 条生图任务摘要，以及数据目录路径。适合在生图前快速核对连接与账号状态。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        json!({
            "name": "CreativeMode",
            "description": "渐进式披露画师串工作台三大创作模式的官方 V5 提示词规范（唯一真相源，实时同步工作台气泡模式设置）：default=默认模式（普通画/单张插画/CG，严禁写漫画/分格/气泡 Tag）；comic=漫画模式（多格整页漫画）；single_panel_comic=单分镜漫画（一页一主分镜连续差分图，可选另加 1–2 个分镜叠图）。支持按 stage 分阶段按需加载：prompt_and_generate（默认，写词与出图规范+禁令）/ visual_repair（视觉审图与局部精修）/ typeset（后期漫画气泡与中文嵌字+去 AI 味文案铁律）/ full（完整规范）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["get", "list", "set", "get_spec"],
                        "description": "操作类型：get=查看当前激活模式；list=列出三大创作模式说明；set=切换当前激活模式并返回对应阶段规范；get_spec=按阶段读取指定模式（省略 mode 则读当前模式）的 V5 创作规范。"
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["default", "comic", "single_panel_comic"],
                        "description": "目标创作模式（action 为 set 时必填；action 为 get_spec 时可选，省略则使用当前激活模式）。"
                    },
                    "stage": {
                        "type": "string",
                        "enum": ["prompt_and_generate", "visual_repair", "typeset", "full"],
                        "description": "渐进式披露阶段（默认 prompt_and_generate）：写词出图前载 prompt_and_generate；需修图时按需载 visual_repair；仅漫画/单分镜模式准备嵌字前按需载 typeset。"
                    }
                },
                "required": []
            }
        }),
    ];

    for &name in EXPOSED_TOOLS {
        if let Some(tool) = services.agent.tools.get(name) {
            let spec = tool.spec();
            let desc = resolved_tool_description(&spec.name, &spec.description);
            let schema = resolved_tool_schema(&spec.name, &spec.schema);
            out.push(json!({
                "name": spec.name,
                "description": desc,
                "inputSchema": schema,
            }));
        }
    }

    out
}

async fn call_mcp_tool(name: &str, arguments: Value, services: &Services) -> Value {
    if name == "WorkbenchStatus" {
        return call_workbench_status(services);
    }
    if name == "CreativeMode" {
        return call_creative_mode(arguments, services);
    }

    if !EXPOSED_TOOLS.contains(&name) {
        return mcp_tool_error(format!("未知或未开放的 MCP 工具：{name}"));
    }

    let Some(tool) = services.agent.tools.get(name) else {
        return mcp_tool_error(format!("工作台工具未注册：{name}"));
    };

    if let Err(e) = tool.validate(&arguments) {
        return mcp_tool_error(format!("参数校验失败：{e}"));
    }

    let (ctx, _abort_handle) =
        ToolUseContext::builder(AgentId::new(), services.data_dir.clone()).build();
    let invocation = ToolInvocation {
        id: MessageId::new(),
        input: arguments,
        context: &ctx,
    };

    match tool.execute(invocation).await {
        Ok(mut res) => {
            enrich_blob_file_paths(&mut res.content, services);
            let text = serde_json::to_string_pretty(&res.content)
                .unwrap_or_else(|_| res.content.to_string());
            let mut content = vec![json!({
                "type": "text",
                "text": text,
            })];

            for img in &res.images {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&img.bytes);
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": img.mime,
                }));
            }

            // 渐进式披露：仅在出图/修图工具成功产出图像后自动附带验图提醒，出图前零 Token 开销
            if !res.is_error
                && !res.images.is_empty()
                && matches!(name, "NovelAI" | "NovelAIInpaint" | "ImageOverlay")
            {
                content.push(json!({
                    "type": "text",
                    "text": prompts::image_review_reminder(),
                }));
            }

            json!({
                "content": content,
                "isError": res.is_error,
            })
        }
        Err(e) => mcp_tool_error(format!("工具执行异常：{e}")),
    }
}

fn call_creative_mode(arguments: Value, services: &Services) -> Value {
    let action = arguments
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("get");
    let bubble_mode = resolve_bubble_mode(services);
    let bubble_mode_key = prompts::bubble_mode_key(bubble_mode);

    let payload = match action {
        "list" => {
            let cur = current_mcp_mode();
            json!({
                "ok": true,
                "activeMode": cur.as_key(),
                "activeModeName": cur.display_name(),
                "bubbleMode": bubble_mode_key,
                "modes": available_modes_json(),
            })
        }
        "get" => {
            let cur = current_mcp_mode();
            json!({
                "ok": true,
                "mode": cur.as_key(),
                "name": cur.display_name(),
                "usesComicBubbles": cur.uses_comic_bubbles(),
                "bubbleMode": bubble_mode_key,
                "modes": available_modes_json(),
            })
        }
        "set" => {
            let Some(raw_mode) = arguments.get("mode").and_then(Value::as_str) else {
                return mcp_tool_error(
                    "CreativeMode(action: \"set\") 缺少必填参数 `mode`（可选：default / comic / single_panel_comic）",
                );
            };
            let Some(next) = parse_creative_mode_strict(raw_mode) else {
                return mcp_tool_error(format!(
                    "无效的创作模式 `{raw_mode}`，仅支持：default / comic / single_panel_comic"
                ));
            };
            let stage_raw = arguments
                .get("stage")
                .and_then(Value::as_str)
                .unwrap_or("prompt_and_generate");
            let (spec, stage_key) = match render_stage_spec(next, bubble_mode, stage_raw) {
                Ok(v) => v,
                Err(msg) => return mcp_tool_error(msg),
            };
            let prev = current_mcp_mode();
            set_mcp_mode(next);
            json!({
                "ok": true,
                "previousMode": prev.as_key(),
                "mode": next.as_key(),
                "name": next.display_name(),
                "stage": stage_key,
                "nextStages": next_stages_for_mode(next),
                "usesComicBubbles": next.uses_comic_bubbles(),
                "bubbleMode": bubble_mode_key,
                "spec": spec,
            })
        }
        "get_spec" => {
            let target = match arguments.get("mode").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => match parse_creative_mode_strict(raw) {
                    Some(m) => m,
                    None => {
                        return mcp_tool_error(format!(
                            "无效的创作模式 `{raw}`，仅支持：default / comic / single_panel_comic"
                        ));
                    }
                },
                _ => current_mcp_mode(),
            };
            let stage_raw = arguments
                .get("stage")
                .and_then(Value::as_str)
                .unwrap_or("prompt_and_generate");
            let (spec, stage_key) = match render_stage_spec(target, bubble_mode, stage_raw) {
                Ok(v) => v,
                Err(msg) => return mcp_tool_error(msg),
            };
            json!({
                "ok": true,
                "mode": target.as_key(),
                "name": target.display_name(),
                "stage": stage_key,
                "nextStages": next_stages_for_mode(target),
                "usesComicBubbles": target.uses_comic_bubbles(),
                "bubbleMode": bubble_mode_key,
                "spec": spec,
            })
        }
        other => {
            return mcp_tool_error(format!(
                "CreativeMode 不支持的 action `{other}`，仅支持：get / list / set / get_spec"
            ));
        }
    };

    json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string()),
        }],
        "isError": false,
    })
}

fn call_workbench_status(services: &Services) -> Value {
    let cur_mode = current_mcp_mode();
    let bubble_mode = resolve_bubble_mode(services);
    let accounts = services.generation.accounts.list();
    let has_usable_account = services.generation.accounts.has_usable();
    let basket = services.gallery.basket().unwrap_or_default();
    let recent_jobs = services
        .generation
        .list_jobs()
        .unwrap_or_default()
        .into_iter()
        .take(5)
        .map(|j| {
            json!({
                "id": j.get("id"),
                "status": j.get("status"),
                "source": j.get("source"),
                "createdAt": j.get("createdAt"),
                "error": j.get("error"),
            })
        })
        .collect::<Vec<_>>();

    let payload = json!({
        "ok": true,
        "server": SERVER_NAME,
        "version": SERVER_VERSION,
        "creativeMode": cur_mode.as_key(),
        "creativeModeName": cur_mode.display_name(),
        "bubbleMode": prompts::bubble_mode_key(bubble_mode),
        "availableModes": available_modes_json(),
        "dataDir": services.data_dir.to_string_lossy(),
        "accountCount": accounts.len(),
        "hasUsableAccount": has_usable_account,
        "basketCount": basket.len(),
        "basket": basket,
        "recentJobs": recent_jobs,
    });

    json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string()),
        }],
        "isError": false,
    })
}

/// 为包含 `blobHash` 的返回对象补全本地磁盘绝对路径 `filePath`，便于外部客户端直接打开/引用图片。
fn enrich_blob_file_paths(val: &mut Value, services: &Services) {
    match val {
        Value::Object(map) => {
            if let Some(hash) = map.get("blobHash").and_then(Value::as_str).map(str::to_string) {
                if !map.contains_key("filePath") {
                    if let Some(path) = services.kernel.blobs.find(&hash) {
                        map.insert(
                            "filePath".into(),
                            Value::String(path.to_string_lossy().into_owned()),
                        );
                    }
                }
            }
            for v in map.values_mut() {
                enrich_blob_file_paths(v, services);
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                enrich_blob_file_paths(item, services);
            }
        }
        _ => {}
    }
}

fn mcp_tool_error(msg: impl Into<String>) -> Value {
    json!({
        "content": [{
            "type": "text",
            "text": msg.into(),
        }],
        "isError": true,
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[tokio::test]
    async fn parses_content_length_http_request() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let raw = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:19876\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let mut reader = BufReader::new(Cursor::new(raw.into_bytes()));
        let req = read_http_request(&mut reader).await.unwrap().unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/mcp");
        assert_eq!(String::from_utf8(req.body).unwrap(), body);
    }

    #[tokio::test]
    async fn parses_chunked_http_request() {
        let raw = concat!(
            "POST /mcp HTTP/1.1\r\n",
            "Transfer-Encoding: chunked\r\n\r\n",
            "11\r\n{\"jsonrpc\":\"2.0\",\r\n",
            "18\r\n\"id\":1,\"method\":\"ping\"}\r\n",
            "0\r\n\r\n"
        );
        let mut reader = BufReader::new(Cursor::new(raw.as_bytes().to_vec()));
        let req = read_http_request(&mut reader).await.unwrap().unwrap();
        assert_eq!(
            String::from_utf8(req.body).unwrap(),
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#
        );
    }

    #[tokio::test]
    async fn mcp_initialize_and_tools_list_work() {
        let dir = tempfile::tempdir().unwrap();
        let services = Arc::new(crate::app::build(dir.path()).unwrap());

        let (init_resp, sid) = dispatch_jsonrpc(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1.0" }
                }
            }),
            None,
            services.clone(),
        )
        .await;
        let init_resp = init_resp.unwrap();
        assert!(sid.is_some());
        assert_eq!(init_resp["result"]["serverInfo"]["name"], SERVER_NAME);

        let (list_resp, _) = dispatch_jsonrpc(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }),
            sid.clone(),
            services.clone(),
        )
        .await;
        let tools = list_resp.unwrap()["result"]["tools"].as_array().unwrap().clone();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert!(names.contains(&"WorkbenchStatus"));
        assert!(names.contains(&"CreativeMode"));
        assert!(names.contains(&"NovelAI"));
        assert!(names.contains(&"StudioWorkspace"));
        assert!(names.contains(&"ArtistBasket"));

        let (prompts_resp, _) = dispatch_jsonrpc(
            json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "prompts/list",
                "params": {}
            }),
            sid.clone(),
            services.clone(),
        )
        .await;
        let prompts_resp = prompts_resp.unwrap();
        let prompt_names: Vec<&str> = prompts_resp["result"]["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(prompt_names, vec!["default", "comic", "single_panel_comic"]);

        let (set_mode_resp, _) = dispatch_jsonrpc(
            json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "tools/call",
                "params": {
                    "name": "CreativeMode",
                    "arguments": { "action": "set", "mode": "single_panel_comic" }
                }
            }),
            sid.clone(),
            services.clone(),
        )
        .await;
        let set_mode_resp = set_mode_resp.unwrap();
        assert_eq!(set_mode_resp["result"]["isError"], false);
        assert!(set_mode_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("single_panel_comic"));
        set_mcp_mode(CreativeMode::Default);

        let (status_resp, _) = dispatch_jsonrpc(
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "WorkbenchStatus",
                    "arguments": {}
                }
            }),
            sid,
            services,
        )
        .await;
        let status_resp = status_resp.unwrap();
        assert_eq!(status_resp["result"]["isError"], false);
    }
}
