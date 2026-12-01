//! 工具运行时自定义配置引擎：
//! 1. Schema 裁剪与字段描述覆盖（`resolved_tool_schema`）
//! 2. 执行前入参整形（剥离关闭参数、注入默认值、强制锁定值：`apply_tool_input_config`）
//! 3. 回传给大模型的输出整形（视觉图片开关、黑白名单嵌套路径裁剪、附加提示语：`apply_tool_output_config`）
//! 4. 全部内置工具的预设返回字段目录（`tool_output_catalog`）

use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};

use serde_json::{Map, Value};

use crate::contexts::agent::ai::chat::AttachmentBytes;
use crate::contexts::agent::types::{ToolCustomConfig, ToolOutputFieldDto, ToolReturnMode};

fn tool_custom_configs_store() -> &'static Mutex<BTreeMap<String, ToolCustomConfig>> {
    static MAP: OnceLock<Mutex<BTreeMap<String, ToolCustomConfig>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// 用设置页持久化配置替换进程级工具自定义配置表。
pub fn set_tool_custom_configs(map: BTreeMap<String, ToolCustomConfig>) {
    if let Ok(mut g) = tool_custom_configs_store().lock() {
        *g = map;
    }
}

/// 读取指定工具当前的自定义配置快照。
pub fn get_tool_custom_config(name: &str) -> Option<ToolCustomConfig> {
    tool_custom_configs_store()
        .lock()
        .ok()
        .and_then(|g| g.get(name).cloned())
}

/// 返回按自定义配置裁剪/覆盖描述后的 JSON Schema（供发给大模型使用）。
pub fn resolved_tool_schema(name: &str, builtin: &Value) -> Value {
    let Some(cfg) = get_tool_custom_config(name) else {
        return builtin.clone();
    };
    apply_schema_config(builtin, &cfg)
}

pub fn apply_schema_config(builtin: &Value, cfg: &ToolCustomConfig) -> Value {
    if cfg.disabled_params.is_empty() && cfg.param_descriptions.is_empty() {
        return builtin.clone();
    }
    let mut out = builtin.clone();
    let disabled: HashSet<&str> = cfg.disabled_params.iter().map(String::as_str).collect();

    if let Some(obj) = out.as_object_mut() {
        if let Some(props) = obj.get_mut("properties").and_then(Value::as_object_mut) {
            for key in &disabled {
                props.remove(*key);
            }
            for (k, desc) in &cfg.param_descriptions {
                if desc.trim().is_empty() || disabled.contains(k.as_str()) {
                    continue;
                }
                if let Some(prop_obj) = props.get_mut(k).and_then(Value::as_object_mut) {
                    prop_obj.insert("description".into(), Value::String(desc.clone()));
                }
            }
        }
        if let Some(req) = obj.get_mut("required").and_then(Value::as_array_mut) {
            req.retain(|v| v.as_str().map(|s| !disabled.contains(s)).unwrap_or(true));
        }
    }
    out
}

/// 在工具真正执行前按自定义配置整形入参：
/// 1. 剥离被关闭的参数（防止模型幻觉传入）；
/// 2. 对未传入或 null 的字段注入 `param_defaults`；
/// 3. 对 `locked_params` 强制覆盖为 `param_defaults[k]`。
pub fn apply_tool_input_config(name: &str, input: &Value) -> Value {
    let Some(cfg) = get_tool_custom_config(name) else {
        return input.clone();
    };
    apply_input_config(input, &cfg)
}

pub fn apply_input_config(input: &Value, cfg: &ToolCustomConfig) -> Value {
    if cfg.disabled_params.is_empty()
        && cfg.param_defaults.is_empty()
        && cfg.locked_params.is_empty()
    {
        return input.clone();
    }
    let Some(orig_obj) = input.as_object() else {
        return input.clone();
    };
    let mut obj = orig_obj.clone();
    for key in &cfg.disabled_params {
        obj.remove(key);
    }
    for (key, default_val) in &cfg.param_defaults {
        let missing = match obj.get(key) {
            None | Some(Value::Null) => true,
            _ => false,
        };
        if missing {
            obj.insert(key.clone(), default_val.clone());
        }
    }
    for key in &cfg.locked_params {
        if let Some(locked_val) = cfg.param_defaults.get(key) {
            obj.insert(key.clone(), locked_val.clone());
        }
    }
    Value::Object(obj)
}

/// 在将工具结果回传给大模型（`chat.tool_results`）前应用返回定制规则。
/// 注意：不影响发往前端 UI 的 `MessageEvent::ToolResult`，确保聊天气泡渲染完整。
pub fn apply_tool_output_config(
    name: &str,
    content: &Value,
    images: &[AttachmentBytes],
    is_error: bool,
) -> (Value, Vec<AttachmentBytes>) {
    if is_error {
        return (content.clone(), images.to_vec());
    }
    let Some(cfg) = get_tool_custom_config(name) else {
        return (content.clone(), images.to_vec());
    };
    apply_output_config(content, images, &cfg)
}

pub fn apply_output_config(
    content: &Value,
    images: &[AttachmentBytes],
    cfg: &ToolCustomConfig,
) -> (Value, Vec<AttachmentBytes>) {
    let out_images = if cfg.return_images == Some(false) {
        Vec::new()
    } else {
        images.to_vec()
    };

    let mut out_content = match cfg.return_mode {
        ToolReturnMode::Filter => {
            if cfg.disabled_return_fields.is_empty() {
                content.clone()
            } else {
                let mut cloned = content.clone();
                for path in &cfg.disabled_return_fields {
                    let segs = parse_path_segments(path);
                    if !segs.is_empty() {
                        remove_path(&mut cloned, &segs);
                    }
                }
                cloned
            }
        }
        ToolReturnMode::Whitelist => {
            if cfg.allowed_return_fields.is_empty() {
                content.clone()
            } else {
                let mut projected = Value::Object(Map::new());
                for path in &cfg.allowed_return_fields {
                    let segs = parse_path_segments(path);
                    if !segs.is_empty() {
                        copy_path(content, &mut projected, &segs);
                    }
                }
                projected
            }
        }
    };

    if let Some(note) = cfg
        .extra_return_note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(obj) = out_content.as_object_mut() {
            obj.insert("customNote".into(), Value::String(note.to_string()));
        } else {
            let mut m = Map::new();
            m.insert("result".into(), out_content);
            m.insert("customNote".into(), Value::String(note.to_string()));
            out_content = Value::Object(m);
        }
    }

    (out_content, out_images)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathSeg {
    Key(String),
    ArrayKey(String),
}

fn parse_path_segments(raw: &str) -> Vec<PathSeg> {
    raw.trim()
        .split('.')
        .filter(|s| !s.trim().is_empty())
        .map(|part| {
            let p = part.trim();
            if let Some(stripped) = p.strip_suffix("[]") {
                PathSeg::ArrayKey(stripped.to_string())
            } else {
                PathSeg::Key(p.to_string())
            }
        })
        .filter(|seg| match seg {
            PathSeg::Key(k) | PathSeg::ArrayKey(k) => !k.is_empty(),
        })
        .collect()
}

fn remove_path(val: &mut Value, segs: &[PathSeg]) {
    let Some((first, rest)) = segs.split_first() else {
        return;
    };
    let Some(obj) = val.as_object_mut() else {
        return;
    };
    match first {
        PathSeg::Key(k) => {
            if rest.is_empty() {
                obj.remove(k);
            } else if let Some(child) = obj.get_mut(k) {
                remove_path(child, rest);
            }
        }
        PathSeg::ArrayKey(k) => {
            if rest.is_empty() {
                obj.remove(k);
            } else if let Some(arr) = obj.get_mut(k).and_then(Value::as_array_mut) {
                for item in arr {
                    remove_path(item, rest);
                }
            }
        }
    }
}

fn copy_path(src: &Value, dst: &mut Value, segs: &[PathSeg]) {
    let Some((first, rest)) = segs.split_first() else {
        return;
    };
    let Some(src_obj) = src.as_object() else {
        return;
    };
    if !dst.is_object() {
        *dst = Value::Object(Map::new());
    }
    let dst_obj = dst.as_object_mut().expect("dst is object");

    match first {
        PathSeg::Key(k) => {
            let Some(src_child) = src_obj.get(k) else {
                return;
            };
            if rest.is_empty() {
                dst_obj.insert(k.clone(), src_child.clone());
            } else {
                let entry = dst_obj
                    .entry(k.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                copy_path(src_child, entry, rest);
            }
        }
        PathSeg::ArrayKey(k) => {
            let Some(src_arr) = src_obj.get(k).and_then(Value::as_array) else {
                return;
            };
            if rest.is_empty() {
                dst_obj.insert(k.clone(), Value::Array(src_arr.clone()));
            } else {
                let entry = dst_obj
                    .entry(k.clone())
                    .or_insert_with(|| Value::Array(vec![Value::Object(Map::new()); src_arr.len()]));
                if let Some(dst_arr) = entry.as_array_mut() {
                    if dst_arr.len() < src_arr.len() {
                        dst_arr.resize(src_arr.len(), Value::Object(Map::new()));
                    }
                    for (s_item, d_item) in src_arr.iter().zip(dst_arr.iter_mut()) {
                        copy_path(s_item, d_item, rest);
                    }
                }
            }
        }
    }
}

fn field(key: &str, label: &str, description: &str) -> ToolOutputFieldDto {
    ToolOutputFieldDto {
        key: key.into(),
        label: label.into(),
        description: description.into(),
    }
}

/// 返回各内置工具是否支持视觉图片返回及预设的常见返回字段目录。
pub fn tool_output_catalog(name: &str) -> (bool, Vec<ToolOutputFieldDto>) {
    match name {
        "NovelAI" => (
            true,
            vec![
                field("jobId", "任务 ID", "生图任务标识（用于 reuse_job_id 复用参数）"),
                field("status", "任务状态", "完成/失败状态标识"),
                field("count", "成图数量", "本次生成的图片张数"),
                field("images", "成图列表", "每张图片的 url、blobHash、宽高、seed"),
                field("images[].blobHash", "图片哈希", "成图 SHA-256（供后续嵌字/贴图引用）"),
                field("images[].url", "图片地址", "工作台 wb:// 图片访问地址"),
                field("images[].seed", "随机种子", "成图实际使用的随机种子"),
                field("prompt", "实际主提示词", "剥离分组并拼接画师串后的最终正向词"),
                field("usedBasket", "是否拼接篮子", "本次是否自动拼接了画师串篮子"),
                field("reusedFrom", "复用来源", "通过 reuse_job_id 复用时的原任务标识"),
            ],
        ),
        "StudioWorkspace" => (
            false,
            vec![
                field("hasOpenStudioTab", "是否存在生图室", "get 操作返回当前是否打开了生图室"),
                field("tabId", "生图室标签 ID", "本次读写的目标生图室标签页 ID"),
                field("isActiveTabStudio", "是否当前激活页", "目标生图室是否为当前聚焦标签"),
                field("form", "完整生图表单", "get 返回的完整表单对象（含 prompt/uc/characters/参数）"),
                field("form.prompt", "表单正向词", "当前生图室主体正向提示词"),
                field("form.uc", "表单负向词", "当前生图室全局负向词"),
                field("form.characters", "表单角色卡", "当前生图室全部角色卡与坐标"),
                field("updated", "是否更新成功", "update 操作的成功标识"),
                field("characterCount", "角色卡数量", "更新后的角色卡条数"),
                field("width", "画布宽度", "更新后的目标宽度"),
                field("height", "画布高度", "更新后的目标高度"),
                field("submitted", "是否已提交生图", "generate 操作的提交状态"),
                field("jobId", "生图任务 ID", "generate 提交后的任务 ID"),
            ],
        ),
        "WritePromptCard" => (
            true,
            vec![
                field("kind", "卡片类型", "结构化提示词卡片类型标识"),
                field("title", "卡片标题", "提示词卡片标题"),
                field("mode", "画面形式", "illustration / single_panel_comic / multi_panel_comic"),
                field("layoutTechniques", "分镜手法", "本次使用的布局与分镜手法数组"),
                field("layoutXml", "布局 XML", "可视化画布切格声明"),
                field("notes", "构图说明", "中文构图与分镜说明"),
                field("prompt", "主体提示词", "完整正向主体提示词"),
                field("uc", "全局负向词", "可选全局 UC"),
                field("characters", "角色卡列表", "角色槽列表与归一化坐标"),
                field("useCoords", "启用坐标", "是否开启多角色坐标定位"),
            ],
        ),
        "ComicTypeset" => (
            true,
            vec![
                field("action", "执行动作", "detect / clean / typeset / grid / draw_bubbles"),
                field("jobId", "任务 ID", "派生图记录的任务 ID"),
                field("blobHash", "成图哈希", "处理后成图的 SHA-256 哈希"),
                field("url", "成图地址", "工作台 wb:// 图片地址"),
                field("images", "成图列表", "含 url 与宽高的成图数组"),
                field("width", "图片宽度", "底图或标注图宽度"),
                field("height", "图片高度", "底图或标注图高度"),
                field("bubbles", "检测气泡列表", "detect 返回的气泡 id、bbox 与置信度"),
                field("drawn", "已绘制气泡信息", "draw_bubbles 返回的气泡位置与字号详情"),
                field("hint", "操作引导提示", "下一步推荐操作提示"),
            ],
        ),
        "ImageOverlay" => (
            true,
            vec![
                field("action", "执行动作", "grid / composite"),
                field("jobId", "任务 ID", "合成图记录的任务 ID"),
                field("blobHash", "合成图哈希", "合成图 SHA-256 哈希"),
                field("url", "合成图地址", "工作台 wb:// 图片地址"),
                field("images", "合成图列表", "含 url 与宽高的合成图数组"),
                field("canvasScale", "画布放大倍率", "实际生效的底图放大倍率"),
                field("outputWidth", "输出宽度", "合成图最终像素宽度"),
                field("outputHeight", "输出高度", "合成图最终像素高度"),
                field("patchCount", "贴图数量", "本次合成的贴图张数"),
                field("patches", "贴图明细", "每张贴图的像素框、适配模式与源哈希"),
                field("hint", "连贯性提示", "grid 模式返回的跨格连贯性核对提示"),
            ],
        ),
        "ReadImage" => (
            true,
            vec![
                field("source", "图片来源", "实际解析的图片来源类型"),
                field("blobHash", "图片哈希", "工作台 Blob SHA-256"),
                field("url", "图片地址", "图片访问地址"),
                field("images", "图片列表", "含 url 与宽高的图片数组"),
                field("width", "图片宽度", "原图宽度"),
                field("height", "图片高度", "原图高度"),
                field("metadata", "图片元数据", "图库/生图记录附带的提示词与参数信息"),
            ],
        ),
        "ArtistBasket" => (
            false,
            vec![
                field("items", "篮子画师列表", "当前篮子中的所有画师与权重"),
                field("count", "画师数量", "篮子内画师总数"),
                field("prompt", "拼接画师串", "可直接填入生图室的画师串文本"),
            ],
        ),
        "GallerySearch" => (
            false,
            vec![
                field("albums", "收藏夹列表", "本地图库收藏夹列表"),
                field("items", "检索结果列表", "匹配的作品 ID、画师、标签与哈希"),
                field("total", "命中总数", "匹配作品总条数"),
            ],
        ),
        "GalleryProject" => (
            false,
            vec![
                field("album", "目录信息", "创建或更新后的项目/目录对象"),
                field("folders", "预建目录", "创建漫画项目时初始化的模板子目录映射"),
                field("roots", "目录树", "图库完整嵌套目录树"),
                field("doc", "文档内容", "读取或写入的项目 Markdown 文档"),
                field("item", "归档作品", "归档或更新后的作品对象"),
            ],
        ),
        "MediaDanbooru" => (
            false,
            vec![
                field("tags", "候选标签列表", "suggest_tags 返回的英文标签与帖子数"),
                field("artists", "画师列表", "search_artists 返回的画师条目"),
                field("posts", "作品列表", "search_posts / artist_preview 返回的作品信息"),
            ],
        ),
        "AskUser" => (
            false,
            vec![
                field("answer", "用户回答", "用户选择或输入的综合回答文本"),
                field("items", "逐题回答列表", "多题场景下每道题的 prompt 与 answer"),
            ],
        ),
        "TodoList" => (
            false,
            vec![
                field("items", "任务清单", "当前所有待办项及其状态"),
                field("summary", "完成统计", "待办总数与已完成数"),
            ],
        ),
        "Agent" => (
            false,
            vec![
                field("result", "子代理结论", "子代理最终返回的文本结论"),
                field("child_session_id", "子会话 ID", "用于点击查看子代理执行记录"),
                field("status", "执行状态", "子代理运行状态"),
            ],
        ),
        "ReadUserInput" => (
            false,
            vec![
                field("content", "用户输入正文", "从 input.txt 读取的完整内容"),
                field("file", "文件名", "读取的文件名称"),
            ],
        ),
        "FixToolCall" => (
            false,
            vec![
                field("amended_tool", "被修正工具名", "实际重新执行的原工具名称"),
                field("target_call_id", "原调用 ID", "被修正的失败调用 ID"),
            ],
        ),
        _ => (false, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn schema_config_prunes_disabled_params_and_overrides_descriptions() {
        let builtin = json!({
            "type": "object",
            "required": ["action", "prompt"],
            "properties": {
                "action": { "type": "string", "description": "orig action" },
                "prompt": { "type": "string", "description": "orig prompt" },
                "width": { "type": "integer", "description": "orig width" }
            }
        });
        let cfg = ToolCustomConfig {
            disabled_params: vec!["width".into(), "prompt".into()],
            param_descriptions: BTreeMap::from([("action".into(), "custom action".into())]),
            ..Default::default()
        };
        let out = apply_schema_config(&builtin, &cfg);
        assert!(out["properties"].get("width").is_none());
        assert!(out["properties"].get("prompt").is_none());
        assert_eq!(out["properties"]["action"]["description"], "custom action");
        assert_eq!(out["required"], json!(["action"]));
    }

    #[test]
    fn input_config_strips_disabled_injects_defaults_and_enforces_locks() {
        let input = json!({
            "prompt": "1girl",
            "width": 1024,
            "steps": 40
        });
        let cfg = ToolCustomConfig {
            disabled_params: vec!["width".into()],
            param_defaults: BTreeMap::from([
                ("prepend_basket".into(), json!(true)),
                ("steps".into(), json!(28)),
            ]),
            locked_params: vec!["steps".into()],
            ..Default::default()
        };
        let out = apply_input_config(&input, &cfg);
        assert!(out.get("width").is_none());
        assert_eq!(out["prepend_basket"], json!(true));
        assert_eq!(out["steps"], json!(28));
        assert_eq!(out["prompt"], json!("1girl"));
    }

    #[test]
    fn output_config_filters_nested_paths_and_images_and_whitelists() {
        let content = json!({
            "jobId": "j-1",
            "prompt": "very long prompt",
            "images": [
                { "blobHash": "abc", "url": "wb://abc", "seed": 123 }
            ],
            "form": { "prompt": "p", "uc": "bad" }
        });
        let img = AttachmentBytes {
            bytes: vec![1, 2, 3],
            mime: "image/png".into(),
            media_role: None,
            source_url: None,
        };

        // Filter mode: remove prompt, images[].url, form.uc, and drop image attachments
        let filter_cfg = ToolCustomConfig {
            return_images: Some(false),
            return_mode: ToolReturnMode::Filter,
            disabled_return_fields: vec!["prompt".into(), "images[].url".into(), "form.uc".into()],
            extra_return_note: Some("检查发饰连贯性".into()),
            ..Default::default()
        };
        let (filtered, imgs) = apply_output_config(&content, &[img.clone()], &filter_cfg);
        assert!(imgs.is_empty());
        assert!(filtered.get("prompt").is_none());
        assert!(filtered["images"][0].get("url").is_none());
        assert_eq!(filtered["images"][0]["blobHash"], "abc");
        assert!(filtered["form"].get("uc").is_none());
        assert_eq!(filtered["form"]["prompt"], "p");
        assert_eq!(filtered["customNote"], "检查发饰连贯性");

        // Whitelist mode: keep only jobId and images[].blobHash
        let wl_cfg = ToolCustomConfig {
            return_images: Some(true),
            return_mode: ToolReturnMode::Whitelist,
            allowed_return_fields: vec!["jobId".into(), "images[].blobHash".into()],
            ..Default::default()
        };
        let (projected, imgs2) = apply_output_config(&content, &[img], &wl_cfg);
        assert_eq!(imgs2.len(), 1);
        assert_eq!(
            projected,
            json!({
                "jobId": "j-1",
                "images": [{ "blobHash": "abc" }]
            })
        );
    }
}
