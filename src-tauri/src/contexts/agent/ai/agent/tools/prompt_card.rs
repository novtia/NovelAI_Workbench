//! `WritePromptCard` 工具：以结构化卡片形式输出 NovelAI Diffusion V5 提示词方案。
//!
//! 模型不再在回复正文里直接拼接大段 Markdown 提示词与 ASCII 文本，而是调用本工具
//! 写入结构化数据（形式、手法、ASCII 构图/分镜图、说明、主体 Prompt、全局 UC、
//! 角色槽与坐标、建议尺寸），由前端渲染为交互式卡片，支持一键替换到生图室、
//! 替换并生图或直接提交队列生图。

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use regex::Regex;
use serde_json::{json, Value};

use crate::contexts::agent::ai::agent::tools::read_image::prepare_image_bytes;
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
                description: "以结构化卡片形式交付 NovelAI Diffusion V5 提示词与构图/分镜方案。凡涉及输出、改写或设计生图提示词时，必须调用本工具写入结构化内容，严禁在普通文本回复里直接倾倒大段 Markdown 提示词或 ASCII 图。本工具会自动把 `layout_xml` 分镜格与 `characters` 坐标圆点渲染为可视化预览图作为视觉附件返回给模型检查（便于直接发现圆点过近、偏离方格中心或分布不均导致的留白问题），同时前端渲染为可交互卡片。".into(),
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
                            "description": "主体正向 Prompt（纯英文内容，必须按固定顺序使用内联分组语法并用 `§` 分隔：`[[#画质画风|...]]§[[#画师串|...]]§[[#风格特效|...]]§[[#人物外貌|...]]§[[#环境场景|...]]§[[#漫画元件|...]]§[[#画面剧情|...]]`。其中前三个分组与全局 UC 统称为「画风」，未获用户明确要求修改画风时必须 100% 逐字原样照搬生图室内容，绝对禁止新增或减少任何词；分组之间不要再写逗号，系统生图时会自动把 `§` 转为 `, `；禁含单格差分动作 Tag、台词原文或 Text:）。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "可选全局负向 Prompt。默认务必省略（全局 UC 与 [[#画质画风]] + [[#画师串]] + [[#风格特效]] 统称为「画风」，未获用户明确要求修改画风时绝对禁止新增或减少任何内容）；仅当用户明确点名要求修改画风/全局 UC 时才填写。"
                        },
                        "characters": {
                            "type": "array",
                            "description": "角色槽列表（角色 1 ~ N）。每槽通过 gender、prompt、uc 与归一化画布坐标 (x, y)（x: 0→1 左到右，y: 0→1 上到下）指定该角色整个身体（或非人主体）在画布上的位置与独立特征——坐标表示人的整体身体位置，而非阴茎、口腔等局部部件位置。",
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

            let mut attachments = Vec::new();
            if let Some(preview_png) = render_layout_preview_png(&layout_xml, &characters, width, height) {
                if let Ok((att, _, _)) = prepare_image_bytes(&preview_png) {
                    attachments.push(att);
                }
            }
            payload["layoutPreviewAttached"] = json!(!attachments.is_empty());

            let mut res = if attachments.is_empty() {
                ToolResult::ok(payload)
            } else {
                ToolResult::ok_with_images(payload, attachments)
            };
            res.metadata = Some(json!({
                "kind": "prompt_card",
                "title": title,
                "mode": mode,
            }));
            Ok(res)
        })
    }
}

#[derive(Debug, Clone)]
struct ParsedPanel {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    style: String,
}

fn parse_attr(tag: &str, name: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"(?i)\b{name}\s*=\s*["']([^"']*)["']"#)).ok()?;
    re.captures(tag)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
}

fn parse_ratio(layout_xml: &str, width: Option<i64>, height: Option<i64>) -> (u32, u32) {
    if let (Some(w), Some(h)) = (width, height) {
        if w > 0 && h > 0 {
            let aspect = (w as f32 / h as f32).clamp(0.4, 2.5);
            return scale_canvas_dims(aspect);
        }
    }
    if let Ok(re) = Regex::new(r#"(?i)<canvas\b[^>]*>"#) {
        if let Some(m) = re.find(layout_xml) {
            if let Some(ratio) = parse_attr(m.as_str(), "ratio") {
                if let Some((a, b)) = ratio.split_once(':') {
                    if let (Ok(rw), Ok(rh)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>()) {
                        if rw > 0.0 && rh > 0.0 {
                            return scale_canvas_dims((rw / rh).clamp(0.4, 2.5));
                        }
                    }
                }
            }
        }
    }
    scale_canvas_dims(2.0 / 3.0)
}

fn scale_canvas_dims(aspect: f32) -> (u32, u32) {
    let max_side = 600.0f32;
    if aspect >= 1.0 {
        let w = max_side.round() as u32;
        let h = (max_side / aspect).round().max(240.0) as u32;
        (w, h)
    } else {
        let h = max_side.round() as u32;
        let w = (max_side * aspect).round().max(240.0) as u32;
        (w, h)
    }
}

fn parse_panels(layout_xml: &str) -> Vec<ParsedPanel> {
    let Ok(re) = Regex::new(r#"(?i)<panel\b[^>]*>"#) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in re.find_iter(layout_xml) {
        let tag = m.as_str();
        let x = parse_attr(tag, "x")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.0)
            .clamp(0.0, 100.0);
        let y = parse_attr(tag, "y")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.0)
            .clamp(0.0, 100.0);
        let w = parse_attr(tag, "w")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(100.0)
            .clamp(1.0, 100.0);
        let h = parse_attr(tag, "h")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(100.0)
            .clamp(1.0, 100.0);
        let style = parse_attr(tag, "style")
            .unwrap_or_else(|| "normal".into())
            .to_ascii_lowercase();
        out.push(ParsedPanel { x, y, w, h, style });
    }
    out
}

/// 将 `layout_xml` 与 `characters` 坐标渲染为与前端一致的构图/分镜+角色圆点示意 PNG，
/// 供多模态模型直接目视检查各角色圆点是否在方格内居中、间距是否均匀。
fn render_layout_preview_png(
    layout_xml: &str,
    characters: &[Value],
    width: Option<i64>,
    height: Option<i64>,
) -> Option<Vec<u8>> {
    let panels = parse_panels(layout_xml);
    if panels.is_empty() && characters.is_empty() {
        return None;
    }
    let (cw, ch) = parse_ratio(layout_xml, width, height);
    let pad = 28u32;
    let img_w = cw + pad * 2;
    let img_h = ch + pad * 2;
    let mut img = RgbaImage::from_pixel(img_w, img_h, Rgba([22, 19, 16, 255]));

    // 画布底色
    fill_rect(
        &mut img,
        pad as i32,
        pad as i32,
        cw as i32,
        ch as i32,
        [34, 30, 25, 255],
    );

    // 淡色 0.1~0.9 坐标参考网格线（0.5 中轴略亮）
    for step in 1..10 {
        let t = step as f32 / 10.0;
        let gx = pad as i32 + (t * cw as f32).round() as i32;
        let gy = pad as i32 + (t * ch as f32).round() as i32;
        let alpha = if step == 5 { 0.24 } else { 0.10 };
        draw_vline_blend(&mut img, gx, pad as i32, (pad + ch) as i32, [215, 205, 185], alpha);
        draw_hline_blend(&mut img, gy, pad as i32, (pad + cw) as i32, [215, 205, 185], alpha);
    }

    // 渲染每个分镜格（留 4px 视觉沟槽）
    for (idx, p) in panels.iter().enumerate() {
        let px1 = pad as i32 + ((p.x / 100.0) * cw as f32).round() as i32 + 3;
        let py1 = pad as i32 + ((p.y / 100.0) * ch as f32).round() as i32 + 3;
        let px2 = pad as i32 + (((p.x + p.w).min(100.0) / 100.0) * cw as f32).round() as i32 - 3;
        let py2 = pad as i32 + (((p.y + p.h).min(100.0) / 100.0) * ch as f32).round() as i32 - 3;
        if px2 <= px1 + 6 || py2 <= py1 + 6 {
            continue;
        }
        let fill = if p.style == "overlay" || p.style == "tilted" {
            [44, 38, 30, 255]
        } else {
            [29, 25, 21, 255]
        };
        let border = if p.style == "overlay" || p.style == "tilted" {
            [235, 180, 95, 255]
        } else {
            [205, 198, 186, 255]
        };
        fill_rect(&mut img, px1, py1, px2 - px1, py2 - py1, fill);
        stroke_rect(&mut img, px1, py1, px2 - px1, py2 - py1, 2, border);

        // 左上角 P1/P2... 标签
        let tag = format!("P{}", idx + 1);
        let badge_w = (tag.len() as i32) * 10 + 10;
        fill_rect(&mut img, px1 + 6, py1 + 6, badge_w, 20, [225, 218, 205, 255]);
        draw_bitmap_text(&mut img, &tag, px1 + 11, py1 + 10, 2, [24, 20, 16]);
    }

    // 外框
    stroke_rect(&mut img, pad as i32, pad as i32, cw as i32, ch as i32, 2, [150, 142, 130, 255]);

    // 标出四边 0.2 / 0.5 / 0.8 刻度
    for &(tick, label) in &[(0.2f32, ".2"), (0.5, ".5"), (0.8, ".8")] {
        let tx = pad as i32 + (tick * cw as f32).round() as i32 - 7;
        draw_bitmap_text(&mut img, label, tx, 8, 1, [160, 152, 140]);
        let ty = pad as i32 + (tick * ch as f32).round() as i32 - 3;
        draw_bitmap_text(&mut img, label, 6, ty, 1, [160, 152, 140]);
    }

    // 渲染角色坐标圆点（1..N）
    let radius = (cw.min(ch) as f32 * 0.036).clamp(13.0, 18.0);
    for (idx, c) in characters.iter().enumerate() {
        let x = c.get("x").and_then(Value::as_f64).unwrap_or(0.5) as f32;
        let y = c.get("y").and_then(Value::as_f64).unwrap_or(0.5) as f32;
        let gender = c.get("gender").and_then(Value::as_str).unwrap_or("f");
        let cx = pad as f32 + x.clamp(0.0, 1.0) * cw as f32;
        let cy = pad as f32 + y.clamp(0.0, 1.0) * ch as f32;
        let fill = match gender {
            "m" => [96, 165, 250],
            "o" => [245, 158, 11],
            _ => [244, 114, 152],
        };
        draw_circle_aa(&mut img, cx, cy, radius + 2.0, [20, 18, 16]);
        draw_circle_aa(&mut img, cx, cy, radius, fill);
        let num = (idx + 1).to_string();
        let scale = if num.len() == 1 { 2 } else { 1 };
        let text_w = (num.len() as i32) * (5 * scale + scale) - scale;
        let text_h = 7 * scale;
        draw_bitmap_text(
            &mut img,
            &num,
            cx.round() as i32 - text_w / 2,
            cy.round() as i32 - text_h / 2,
            scale,
            [20, 18, 16],
        );
    }

    let mut buf = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .ok()?;
    Some(buf)
}

fn fill_rect(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, color: [u8; 4]) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x1 = x.max(0);
    let y1 = y.max(0);
    let x2 = (x + w).min(iw);
    let y2 = (y + h).min(ih);
    for py in y1..y2 {
        for px in x1..x2 {
            img.put_pixel(px as u32, py as u32, Rgba(color));
        }
    }
}

fn stroke_rect(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, t: i32, color: [u8; 4]) {
    fill_rect(img, x, y, w, t, color);
    fill_rect(img, x, y + h - t, w, t, color);
    fill_rect(img, x, y, t, h, color);
    fill_rect(img, x + w - t, y, t, h, color);
}

fn blend_px(img: &mut RgbaImage, x: i32, y: i32, color: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    let dst = img.get_pixel_mut(x as u32, y as u32);
    let inv = 1.0 - a;
    *dst = Rgba([
        (dst[0] as f32 * inv + color[0] as f32 * a).round() as u8,
        (dst[1] as f32 * inv + color[1] as f32 * a).round() as u8,
        (dst[2] as f32 * inv + color[2] as f32 * a).round() as u8,
        255,
    ]);
}

fn draw_vline_blend(img: &mut RgbaImage, x: i32, y1: i32, y2: i32, color: [u8; 3], alpha: f32) {
    for y in y1..y2 {
        blend_px(img, x, y, color, alpha);
    }
}

fn draw_hline_blend(img: &mut RgbaImage, y: i32, x1: i32, x2: i32, color: [u8; 3], alpha: f32) {
    for x in x1..x2 {
        blend_px(img, x, y, color, alpha);
    }
}

fn draw_circle_aa(img: &mut RgbaImage, cx: f32, cy: f32, r: f32, color: [u8; 3]) {
    let min_x = (cx - r - 1.5).floor() as i32;
    let max_x = (cx + r + 1.5).ceil() as i32;
    let min_y = (cy - r - 1.5).floor() as i32;
    let max_y = (cy + r + 1.5).ceil() as i32;
    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let d = ((px as f32 - cx).powi(2) + (py as f32 - cy).powi(2)).sqrt();
            if d <= r + 1.0 {
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.01 {
                    blend_px(img, px, py, color, cov);
                }
            }
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        'P' | 'p' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        _ => [0; 7],
    }
}

fn draw_bitmap_text(img: &mut RgbaImage, text: &str, x: i32, y: i32, scale: i32, color: [u8; 3]) {
    let mut cursor_x = x;
    for ch in text.chars() {
        let rows = glyph_5x7(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    fill_rect(
                        img,
                        cursor_x + rx * scale,
                        y + (ry as i32) * scale,
                        scale,
                        scale,
                        [color[0], color[1], color[2], 255],
                    );
                }
            }
        }
        cursor_x += 6 * scale;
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
        assert_eq!(res.content["layoutPreviewAttached"], true);
        assert_eq!(res.images.len(), 1);
    }
}
