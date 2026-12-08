//! `NovelAIInpaint` 工具：基于 NovelAI 原生 Inpainting（`kind: "infill"`）的局部重绘工具。
//!
//! 两阶段精准局部重绘闭环：
//! 1. `action: "grid"`：在底图上叠加 `0.1~0.9` 归一化坐标网格并返回视觉预览，便于模型精准定位要修补的区域；
//! 2. `action: "inpaint"`（默认）：将模型指定的归一化区域（支持矩形 `rect`、椭圆 `ellipse`、多边形 `polygon`，可多区域组合）
//!    栅格化为透明底白色蒙版 PNG，自动继承原图/生图室的画师串与全局 UC，提交 NovelAI `infill` 任务并等待完成后返回成图附件，
//!    可选自动归档到图库/漫画项目目录（受绑定项目范围限制并触发实时同步与回滚记录）。

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use serde_json::{json, Map, Value};

use crate::assets;
use crate::contexts::agent::ai::agent::tools::read_image::prepare_image_bytes;
use crate::contexts::agent::ai::agent::tools::studio_bridge::StudioRpcRegistry;
use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::ai::chat::AttachmentBytes;
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::agent::project_sync::{ProjectSyncChange, ProjectSyncHub};
use crate::contexts::agent::rollback::TurnOpRecorder;
use crate::contexts::comic::bubble_draw::draw_coord_grid;
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;
use crate::contexts::generation::workbench_meta::{self, RawCharacter, WorkbenchPrompt};
use crate::kernel::blobs::Bucket;
use crate::kernel::bus::Kernel;
use crate::util::to_client;

pub const TOOL_NAME: &str = "NovelAIInpaint";
const POLL_INTERVAL_MS: u64 = 350;
const JOB_TIMEOUT_SECS: u64 = 240;

pub struct NovelAIInpaintTool {
    spec: ToolSpec,
    generation: Arc<GenerationService>,
    gallery: Arc<GalleryService>,
    kernel: Arc<Kernel>,
    studio_rpc: Arc<StudioRpcRegistry>,
    recorder: Option<TurnOpRecorder>,
    project_sync: Option<Arc<ProjectSyncHub>>,
}

impl NovelAIInpaintTool {
    pub fn new(
        generation: Arc<GenerationService>,
        gallery: Arc<GalleryService>,
        kernel: Arc<Kernel>,
        studio_rpc: Arc<StudioRpcRegistry>,
        recorder: Option<TurnOpRecorder>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "NovelAI 原生局部重绘（Inpainting）工具：仅重绘画面中指定蒙版区域，蒙版外原图像素 100% 保持不变。适合修手、修崩脸、改局部表情/服装/私处/道具细节。先调用 action=\"grid\" 查看 0.1~0.9 坐标网格确定区域，再调用 action=\"inpaint\" 传入 regions（支持 rect/ellipse/polygon 多区域组合）执行局部重绘并自动返回成品图。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["grid", "inpaint"],
                            "description": "操作类型：grid=在底图上叠加 0.1~0.9 归一化坐标网格以精准定位重绘区域；inpaint=按 regions 生成蒙版并调用 NovelAI 原生 Inpainting 局部重绘（默认）。"
                        },
                        "blob_hash": {
                            "type": "string",
                            "description": "底图来源：64 位 SHA-256、wb:// 地址、/api/blobs/...，或 \"latest\"（最近一张生图/成图）。"
                        },
                        "artwork_id": {
                            "type": "string",
                            "description": "底图来源（与 blob_hash/path 三选一）：本地图库作品 ID。"
                        },
                        "path": {
                            "type": "string",
                            "description": "底图来源（与 blob_hash/artwork_id 三选一）：本机图片文件路径。"
                        },
                        "regions": {
                            "type": "array",
                            "description": "inpaint 必填：需要局部重绘的区域列表（0~1 归一化坐标，左上为 (0,0)，右下为 (1,1)，支持多区域组合一次重绘）。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "shape": {
                                        "type": "string",
                                        "enum": ["rect", "ellipse", "polygon"],
                                        "description": "区域形状：rect=矩形（默认）、ellipse=椭圆（推荐修脸/局部曲线）、polygon=任意多边形。"
                                    },
                                    "box": {
                                        "type": "array",
                                        "items": { "type": "number" },
                                        "minItems": 4,
                                        "maxItems": 4,
                                        "description": "rect/ellipse 必填：归一化矩形 [x1, y1, x2, y2]，满足 0<=x1<x2<=1 且 0<=y1<y2<=1。"
                                    },
                                    "points": {
                                        "type": "array",
                                        "description": "polygon 必填：归一化顶点列表 [[x1,y1], [x2,y2], [x3,y3], ...]（至少 3 个点）。",
                                        "items": {
                                            "type": "array",
                                            "items": { "type": "number" },
                                            "minItems": 2,
                                            "maxItems": 2
                                        }
                                    }
                                }
                            }
                        },
                        "prompt": {
                            "type": "string",
                            "description": "可选：正面提示词（英文 Tag）。省略时自动沿用原图/生图室当前提示词；修改局部内容时建议保留原画师串并明确写出期望出现在重绘区域的新细节。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "可选：全局负面提示词（UC）。重要：为锁死画风，未获用户明确要求修改全局 UC 时务必省略此字段，系统自动 100% 沿用生图室/原图全局 UC。"
                        },
                        "characters": {
                            "type": "array",
                            "description": "可选：V5 多角色槽列表；省略时自动继承原图/生图室角色槽。",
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
                        "use_coords": {
                            "type": "boolean",
                            "description": "是否启用角色槽坐标（省略时自动继承）。"
                        },
                        "inpaint_strength": {
                            "type": "number",
                            "minimum": 0.01,
                            "maximum": 1.0,
                            "description": "蒙版内重绘幅度（0.01~1.0，默认 1.0；值越大改动越彻底，修微表情/微瑕疵可设 0.65~0.85，彻底重画手/脸/衣物可设 0.95~1.0）。"
                        },
                        "strength": {
                            "type": "number",
                            "minimum": 0.01,
                            "maximum": 0.99,
                            "description": "基础图生图强度（0.01~0.99，默认 0.7）。"
                        },
                        "noise": {
                            "type": "number",
                            "minimum": 0.0,
                            "maximum": 0.99,
                            "description": "额外噪声（0.0~0.99，默认 0.0）。"
                        },
                        "steps": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 50,
                            "description": "采样步数（默认沿用生图室设置）。"
                        },
                        "scale": {
                            "type": "number",
                            "minimum": 0,
                            "maximum": 30,
                            "description": "CFG Scale（默认沿用生图室设置）。"
                        },
                        "seed": {
                            "type": "integer",
                            "description": "可选随机种子；不传则随机。"
                        },
                        "n_samples": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 4,
                            "description": "单次并行抽卡张数（1~4，默认 1）。"
                        },
                        "reuse_job_id": {
                            "type": "string",
                            "description": "可选：复用指定历史任务的提示词与参数（支持 \"latest\"），便于基于原图参数微调局部重绘。"
                        },
                        "save_to_album_id": {
                            "type": "string",
                            "description": "可选：局部重绘完成后自动归档到指定图库目录或漫画项目章节目录的 ID。"
                        },
                        "save_name": {
                            "type": "string",
                            "description": "可选：配合 save_to_album_id 使用的归档文件名（如 P01_修脸.png）。"
                        }
                    }
                }),
                read_only: false,
                concurrency_safe: false,
            },
            generation,
            gallery,
            kernel,
            studio_rpc,
            recorder,
            project_sync: None,
        }
    }

    pub fn with_project_sync(mut self, sync: Arc<ProjectSyncHub>) -> Self {
        self.project_sync = Some(sync);
        self
    }

    fn resolve_source_image(
        &self,
        input: &Value,
    ) -> Result<(Vec<u8>, String, Option<Value>), String> {
        let blob_hash = input
            .get("blob_hash")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let artwork_id = input
            .get("artwork_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(raw_ref) = blob_hash {
            if raw_ref.eq_ignore_ascii_case("latest") || raw_ref.eq_ignore_ascii_case("last") {
                let conn = self
                    .kernel
                    .store
                    .connect()
                    .map_err(|e| format!("查询最近生图记录失败：{e}"))?;
                let items_raw: String = conn
                    .query_row(
                        "SELECT items_json FROM projections_jobs
                         WHERE status='done' AND items_json IS NOT NULL AND items_json != '[]'
                         ORDER BY created_at DESC, id DESC LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|_| "当前没有已完成的生图记录，请明确提供 blob_hash、artwork_id 或 path".to_string())?;
                let arr = serde_json::from_str::<Value>(&items_raw)
                    .ok()
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                let hash = arr
                    .iter()
                    .find_map(|it| it["blobHash"].as_str().map(str::to_string))
                    .ok_or_else(|| "最近生图记录中未找到图片哈希".to_string())?;
                let bytes = self
                    .kernel
                    .blobs
                    .get(&hash)
                    .ok_or_else(|| format!("未找到底图 Blob：{hash}"))?;
                return Ok((bytes, hash, None));
            }
            let hash = extract_hash64(raw_ref)
                .ok_or_else(|| format!("无效的 blob_hash：`{raw_ref}`"))?;
            let bytes = self
                .kernel
                .blobs
                .get(&hash)
                .ok_or_else(|| format!("未找到底图 Blob：{hash}"))?;
            return Ok((bytes, hash, None));
        }

        if let Some(aid) = artwork_id {
            let item = self
                .gallery
                .get_item(aid, false)
                .map_err(|e| format!("查询作品失败：{e}"))?
                .ok_or_else(|| format!("未找到作品：`{aid}`"))?;
            let hash = item["hash"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "该作品缺少图片哈希".to_string())?
                .to_string();
            let bytes = self
                .kernel
                .blobs
                .get(&hash)
                .ok_or_else(|| format!("作品原图缺失：{hash}"))?;
            let item_params = item.get("params").cloned().filter(|v| v.is_object());
            return Ok((bytes, hash, item_params));
        }

        if let Some(p) = path {
            let fp = Path::new(p);
            if !fp.is_file() {
                return Err(format!("本机图片不存在：{p}"));
            }
            let bytes = std::fs::read(fp).map_err(|e| format!("读取本机图片失败：{e}"))?;
            let hash = self
                .kernel
                .blobs
                .put(&Bucket::Inputs, &bytes)
                .map_err(|e| format!("缓存底图失败：{e}"))?;
            return Ok((bytes, hash, None));
        }

        Err("请提供底图来源：blob_hash（可为 \"latest\"）、artwork_id 或 path".into())
    }
}

#[derive(Debug, Clone)]
pub enum MaskRegion {
    Rect { x1: f64, y1: f64, x2: f64, y2: f64 },
    Ellipse { x1: f64, y1: f64, x2: f64, y2: f64 },
    Polygon { points: Vec<(f64, f64)> },
}

pub fn parse_mask_regions(val: Option<&Value>) -> Result<Vec<MaskRegion>, String> {
    let arr = val
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "inpaint 需要提供至少一个局部重绘区域 regions".to_string())?;
    let mut regions = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let shape = item
            .get("shape")
            .and_then(Value::as_str)
            .unwrap_or("rect")
            .trim()
            .to_ascii_lowercase();
        match shape.as_str() {
            "rect" | "ellipse" => {
                let b = item
                    .get("box")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("regions[{idx}] 缺少归一化坐标 box: [x1, y1, x2, y2]"))?;
                if b.len() != 4 {
                    return Err(format!("regions[{idx}].box 必须包含 4 个数字 [x1, y1, x2, y2]"));
                }
                let x1 = b[0].as_f64().ok_or_else(|| format!("regions[{idx}].box[0] 必须是数字"))?;
                let y1 = b[1].as_f64().ok_or_else(|| format!("regions[{idx}].box[1] 必须是数字"))?;
                let x2 = b[2].as_f64().ok_or_else(|| format!("regions[{idx}].box[2] 必须是数字"))?;
                let y2 = b[3].as_f64().ok_or_else(|| format!("regions[{idx}].box[3] 必须是数字"))?;
                let (x1, x2) = (x1.clamp(0.0, 1.0), x2.clamp(0.0, 1.0));
                let (y1, y2) = (y1.clamp(0.0, 1.0), y2.clamp(0.0, 1.0));
                if x2 <= x1 + 0.005 || y2 <= y1 + 0.005 {
                    return Err(format!(
                        "regions[{idx}].box 区域过小或无效（需满足 x1 < x2 且 y1 < y2）"
                    ));
                }
                if shape == "ellipse" {
                    regions.push(MaskRegion::Ellipse { x1, y1, x2, y2 });
                } else {
                    regions.push(MaskRegion::Rect { x1, y1, x2, y2 });
                }
            }
            "polygon" => {
                let pts_val = item
                    .get("points")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("regions[{idx}] shape=polygon 缺少 points 顶点数组"))?;
                if pts_val.len() < 3 {
                    return Err(format!("regions[{idx}].points 至少需要 3 个顶点"));
                }
                let mut pts = Vec::with_capacity(pts_val.len());
                for (pi, p) in pts_val.iter().enumerate() {
                    let pair = p
                        .as_array()
                        .filter(|a| a.len() == 2)
                        .ok_or_else(|| format!("regions[{idx}].points[{pi}] 必须是 [x, y]"))?;
                    let px = pair[0]
                        .as_f64()
                        .ok_or_else(|| format!("regions[{idx}].points[{pi}][0] 必须是数字"))?
                        .clamp(0.0, 1.0);
                    let py = pair[1]
                        .as_f64()
                        .ok_or_else(|| format!("regions[{idx}].points[{pi}][1] 必须是数字"))?
                        .clamp(0.0, 1.0);
                    pts.push((px, py));
                }
                regions.push(MaskRegion::Polygon { points: pts });
            }
            other => {
                return Err(format!(
                    "regions[{idx}].shape `{other}` 不支持，必须是 rect / ellipse / polygon"
                ));
            }
        }
    }
    Ok(regions)
}

/// 将归一化区域栅格化为透明底白色蒙版 PNG 字节（与 `nai_images::inpaint_mask_luma` 的 `alpha > 155` 完全兼容）。
pub fn rasterize_mask_png(width: u32, height: u32, regions: &[MaskRegion]) -> Result<Vec<u8>, String> {
    let w = width.max(1);
    let h = height.max(1);
    let mut img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 0]));
    let white = Rgba([255, 255, 255, 255]);
    let wf = w as f64;
    let hf = h as f64;

    let mut painted = 0u64;
    for region in regions {
        match region {
            MaskRegion::Rect { x1, y1, x2, y2 } => {
                let px1 = (x1 * wf).floor().clamp(0.0, wf) as u32;
                let py1 = (y1 * hf).floor().clamp(0.0, hf) as u32;
                let px2 = (x2 * wf).ceil().clamp(0.0, wf) as u32;
                let py2 = (y2 * hf).ceil().clamp(0.0, hf) as u32;
                for y in py1..py2.min(h) {
                    for x in px1..px2.min(w) {
                        img.put_pixel(x, y, white);
                        painted += 1;
                    }
                }
            }
            MaskRegion::Ellipse { x1, y1, x2, y2 } => {
                let cx = ((x1 + x2) * 0.5) * wf;
                let cy = ((y1 + y2) * 0.5) * hf;
                let rx = ((x2 - x1) * 0.5 * wf).max(1.0);
                let ry = ((y2 - y1) * 0.5 * hf).max(1.0);
                let px1 = (x1 * wf).floor().clamp(0.0, wf) as u32;
                let py1 = (y1 * hf).floor().clamp(0.0, hf) as u32;
                let px2 = (x2 * wf).ceil().clamp(0.0, wf) as u32;
                let py2 = (y2 * hf).ceil().clamp(0.0, hf) as u32;
                for y in py1..py2.min(h) {
                    let dy = ((y as f64 + 0.5) - cy) / ry;
                    for x in px1..px2.min(w) {
                        let dx = ((x as f64 + 0.5) - cx) / rx;
                        if dx * dx + dy * dy <= 1.0 {
                            img.put_pixel(x, y, white);
                            painted += 1;
                        }
                    }
                }
            }
            MaskRegion::Polygon { points } => {
                let poly: Vec<(f64, f64)> = points.iter().map(|(x, y)| (x * wf, y * hf)).collect();
                let min_x = poly.iter().map(|p| p.0).fold(wf, f64::min).floor().clamp(0.0, wf) as u32;
                let max_x = poly.iter().map(|p| p.0).fold(0.0, f64::max).ceil().clamp(0.0, wf) as u32;
                let min_y = poly.iter().map(|p| p.1).fold(hf, f64::min).floor().clamp(0.0, hf) as u32;
                let max_y = poly.iter().map(|p| p.1).fold(0.0, f64::max).ceil().clamp(0.0, hf) as u32;
                for y in min_y..max_y.min(h) {
                    let py = y as f64 + 0.5;
                    for x in min_x..max_x.min(w) {
                        let px = x as f64 + 0.5;
                        if point_in_polygon(px, py, &poly) {
                            img.put_pixel(x, y, white);
                            painted += 1;
                        }
                    }
                }
            }
        }
    }

    if painted == 0 {
        return Err("生成的蒙版区域为空，请增大 regions 坐标范围".into());
    }

    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img)
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("编码蒙版 PNG 失败：{e}"))?;
    Ok(out.into_inner())
}

/// 生成直观的「涂抹遮罩预览图」：在底图上将重绘区域叠加上半透明红色高亮并绘制清晰描边，
/// 便于用户在对话卡片中一眼看清模型涂抹的局部重绘范围。
pub fn render_mask_overlay_png(
    src: &DynamicImage,
    mask_png: &[u8],
) -> Result<Vec<u8>, String> {
    let mut base = src.to_rgba8();
    let mask = image::load_from_memory(mask_png)
        .map_err(|e| format!("解码蒙版失败：{e}"))?
        .to_rgba8();
    let (w, h) = base.dimensions();
    let (mw, mh) = mask.dimensions();
    if w == 0 || h == 0 || mw == 0 || mh == 0 {
        return Err("底图或蒙版尺寸无效".into());
    }

    let is_masked = |x: u32, y: u32| -> bool {
        let mx = x.min(mw - 1);
        let my = y.min(mh - 1);
        mask.get_pixel(mx, my)[3] > 155
    };

    // 第一遍：遮罩区域内叠加半透明鲜红色，外部微压暗以突出涂抹区域
    for y in 0..h {
        for x in 0..w {
            let p = base.get_pixel_mut(x, y);
            if is_masked(x, y) {
                let alpha = 0.48_f32;
                p[0] = ((p[0] as f32) * (1.0 - alpha) + 255.0 * alpha) as u8;
                p[1] = ((p[1] as f32) * (1.0 - alpha) + 48.0 * alpha) as u8;
                p[2] = ((p[2] as f32) * (1.0 - alpha) + 72.0 * alpha) as u8;
                p[3] = 255;
            } else {
                p[0] = ((p[0] as f32) * 0.72) as u8;
                p[1] = ((p[1] as f32) * 0.72) as u8;
                p[2] = ((p[2] as f32) * 0.72) as u8;
                p[3] = 255;
            }
        }
    }

    // 第二遍：在遮罩边缘画 2px 亮红/白高对比轮廓线
    let border_color = Rgba([255, 88, 108, 255]);
    for y in 0..h {
        for x in 0..w {
            if !is_masked(x, y) {
                continue;
            }
            let mut on_edge = false;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0
                        || ny < 0
                        || nx >= w as i32
                        || ny >= h as i32
                        || !is_masked(nx as u32, ny as u32)
                    {
                        on_edge = true;
                        break;
                    }
                }
                if on_edge {
                    break;
                }
            }
            if on_edge {
                base.put_pixel(x, y, border_color);
            }
        }
    }

    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(base)
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("编码遮罩预览图失败：{e}"))?;
    Ok(out.into_inner())
}

fn point_in_polygon(px: f64, py: f64, poly: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.saturating_sub(1);
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersect =
            ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn extract_hash64(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(s.to_ascii_lowercase());
    }
    if let Some(pos) = s.find("/blobs/") {
        let tail = &s[pos + 7..];
        let cand: String = tail
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if cand.len() == 64 {
            return Some(cand.to_ascii_lowercase());
        }
    }
    None
}

impl Tool for NovelAIInpaintTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("inpaint")
            .trim();
        if !matches!(action, "grid" | "inpaint") {
            return Err(AppError::Invalid(
                "NovelAIInpaint: action 必须是 \"grid\" 或 \"inpaint\"".into(),
            ));
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let input = &invocation.input;
            let action = input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("inpaint")
                .trim();

            if let Some(target_album) = input
                .get("save_to_album_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Err(msg) = super::ensure_album_in_bound_project(
                    &self.gallery,
                    invocation.context,
                    target_album,
                ) {
                    return Ok(ToolResult::error(msg));
                }
            }

            let (src_bytes, src_hash, item_params) = match self.resolve_source_image(input) {
                Ok(v) => v,
                Err(e) => return Ok(ToolResult::error(e)),
            };
            let src_dyn = match image::load_from_memory(&src_bytes) {
                Ok(i) => i,
                Err(e) => return Ok(ToolResult::error(format!("无法解码底图：{e}"))),
            };
            let (src_w, src_h) = (src_dyn.width(), src_dyn.height());

            if action == "grid" {
                let grid_img = draw_coord_grid(&src_dyn);
                let mut buf = Cursor::new(Vec::new());
                if let Err(e) = DynamicImage::ImageRgba8(grid_img).write_to(&mut buf, ImageFormat::Png) {
                    return Ok(ToolResult::error(format!("生成坐标网格图失败：{e}")));
                }
                let png_bytes = buf.into_inner();
                let grid_hash = self.kernel.blobs.put(&Bucket::Inputs, &png_bytes).ok();
                let att = match prepare_image_bytes(&png_bytes) {
                    Ok((a, _, _)) => a,
                    Err(_) => AttachmentBytes {
                        mime: "image/png".into(),
                        bytes: png_bytes,
                        media_role: None,
                        source_url: None,
                    },
                };
                let grid_images = if let Some(ref gh) = grid_hash {
                    json!([{
                        "blobHash": gh,
                        "url": format!("{}/blobs/{gh}", assets::base()),
                        "width": src_w,
                        "height": src_h,
                        "label": "坐标网格",
                    }])
                } else {
                    json!([])
                };
                return Ok(ToolResult::ok_with_images(
                    json!({
                        "action": "grid",
                        "blobHash": src_hash,
                        "width": src_w,
                        "height": src_h,
                        "images": grid_images,
                        "note": "已叠加 0.1~0.9 归一化坐标网格。请根据网格读出待重绘区域的 box: [x1, y1, x2, y2] 或 polygon points，再调用 NovelAIInpaint(action: \"inpaint\", blob_hash: ..., regions: [...]) 执行局部重绘。"
                    }),
                    vec![att],
                ));
            }

            // action == "inpaint"
            let regions = match parse_mask_regions(input.get("regions")) {
                Ok(r) => r,
                Err(e) => return Ok(ToolResult::error(e)),
            };
            let mask_png = match rasterize_mask_png(src_w, src_h, &regions) {
                Ok(bytes) => bytes,
                Err(e) => return Ok(ToolResult::error(e)),
            };
            let mask_hash = match self.kernel.blobs.put(&Bucket::Inputs, &mask_png) {
                Ok(h) => h,
                Err(e) => return Ok(ToolResult::error(format!("写入蒙版缓存失败：{e}"))),
            };
            let mask_preview_hash = render_mask_overlay_png(&src_dyn, &mask_png)
                .ok()
                .and_then(|bytes| self.kernel.blobs.put(&Bucket::Inputs, &bytes).ok());

            // 继承参数来源优先级：用户显式入参 > reuse_job_id / 底图元数据 > 生图室当前表单 > 全局设置默认值
            let reuse_payload: Option<Value> = input
                .get("reuse_job_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|rk| self.generation.resolve_reusable_payload(rk).ok().flatten())
                .map(|(_, p)| p)
                .or(item_params);

            let studio_form = self
                .studio_rpc
                .call(json!({
                    "action": "get",
                    "open_studio": false,
                    "sessionId": invocation.context.session_id,
                }))
                .await
                .ok()
                .and_then(|v| {
                    if v.get("hasOpenStudioTab").and_then(Value::as_bool) == Some(true) {
                        v.get("form").cloned()
                    } else {
                        None
                    }
                });

            let base_str = |k: &str| -> Option<String> {
                reuse_payload
                    .as_ref()
                    .and_then(|p| p.get(k))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            let studio_str = |k: &str| -> Option<String> {
                studio_form
                    .as_ref()
                    .and_then(|f| f.get(k))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            let studio_i64 = |k: &str| -> Option<i64> {
                studio_form.as_ref().and_then(|f| f.get(k)).and_then(Value::as_i64)
            };
            let studio_f64 = |k: &str| -> Option<f64> {
                studio_form.as_ref().and_then(|f| f.get(k)).and_then(Value::as_f64)
            };

            // 原始（含 `[[#分组|...]]`）提示词，发给 NAI 前统一由 workbench_meta 模块剥离分组
            let base_raw = |k: &str| -> Option<String> {
                reuse_payload
                    .as_ref()
                    .and_then(|p| workbench_meta::raw_text_of(p, k))
            };
            let prompt = input
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| base_raw("prompt"))
                .or_else(|| studio_str("prompt"))
                .unwrap_or_default();
            if workbench_meta::strip_prompt_groups(&prompt).trim().is_empty() {
                return Ok(ToolResult::error(
                    "无法确定局部重绘提示词：请传入 prompt，或确保原图/生图室已有提示词",
                ));
            }

            let cfg = &self.generation.settings;
            let uc = input
                .get("uc")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| base_raw("uc"))
                .or_else(|| studio_str("uc"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "uc")
                        .as_str()
                        .unwrap_or("")
                        .to_string()
                });
            let model = base_str("model")
                .or_else(|| studio_str("model"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "model")
                        .as_str()
                        .unwrap_or("nai-diffusion-5-full")
                        .to_string()
                });
            let v5_mode = base_str("v5Mode")
                .or_else(|| studio_str("v5Mode"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "v5Mode")
                        .as_str()
                        .unwrap_or("anime")
                        .to_string()
                });
            let quality = base_str("quality")
                .or_else(|| studio_str("quality"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "quality")
                        .as_str()
                        .unwrap_or("gallery")
                        .to_string()
                });
            let sampler = base_str("sampler")
                .or_else(|| studio_str("sampler"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "sampler")
                        .as_str()
                        .unwrap_or("k_euler_ancestral")
                        .to_string()
                });
            let noise_schedule = base_str("noiseSchedule")
                .or_else(|| studio_str("noiseSchedule"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "noiseSchedule")
                        .as_str()
                        .unwrap_or("karras")
                        .to_string()
                });
            let steps = input
                .get("steps")
                .and_then(Value::as_i64)
                .or_else(|| studio_i64("steps"))
                .unwrap_or_else(|| cfg.value_i64("generation", "steps", 28))
                .clamp(1, 50);
            let scale = input
                .get("scale")
                .and_then(Value::as_f64)
                .or_else(|| studio_f64("scale"))
                .unwrap_or_else(|| cfg.value_f64("generation", "scale", 5.0))
                .clamp(0.0, 30.0);
            let cfg_rescale = studio_f64("cfgRescale")
                .unwrap_or_else(|| cfg.value_f64("generation", "cfgRescale", 0.0));
            let inpaint_strength = input
                .get("inpaint_strength")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                .clamp(0.01, 1.0);
            let strength = input
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.7)
                .clamp(0.01, 0.99);
            let noise = input
                .get("noise")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 0.99);
            let n_samples = input
                .get("n_samples")
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, 4);

            let raw_chars: Vec<Value> = if let Some(arr) = input.get("characters").and_then(Value::as_array) {
                arr.iter()
                    .filter(|c| c.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                    .cloned()
                    .collect()
            } else if let Some(arr) = reuse_payload.as_ref().and_then(workbench_meta::raw_characters_of) {
                arr
            } else if let Some(arr) = studio_form
                .as_ref()
                .and_then(|f| f.get("characters"))
                .and_then(Value::as_array)
            {
                arr.iter()
                    .filter(|c| c.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            let mut wb_prompt = WorkbenchPrompt {
                prompt,
                uc,
                characters: raw_chars.iter().filter_map(RawCharacter::from_value).collect(),
            };
            wb_prompt.retain_valid_characters();
            let characters = Value::Array(wb_prompt.request_characters());

            let has_chars = characters.as_array().map(|a| !a.is_empty()).unwrap_or(false);
            let use_coords = input
                .get("use_coords")
                .and_then(Value::as_bool)
                .or_else(|| reuse_payload.as_ref().and_then(|p| p.get("useCoords")).and_then(Value::as_bool))
                .or_else(|| studio_form.as_ref().and_then(|f| f.get("useCoords")).and_then(Value::as_bool))
                .unwrap_or(has_chars);

            let mut payload = Map::new();
            payload.insert("kind".into(), json!("infill"));
            payload.insert("source".into(), json!("studio"));
            payload.insert("imageHash".into(), json!(src_hash));
            payload.insert("maskHash".into(), json!(mask_hash));
            payload.insert("inpaintStrength".into(), json!(inpaint_strength));
            payload.insert("strength".into(), json!(strength));
            payload.insert("noise".into(), json!(noise));
            payload.insert("prompt".into(), json!(wb_prompt.request_prompt()));
            payload.insert("uc".into(), json!(wb_prompt.request_uc()));
            payload.insert("model".into(), json!(model));
            payload.insert("effort".into(), json!("high"));
            payload.insert("v5Mode".into(), json!(v5_mode));
            payload.insert("quality".into(), json!(quality));
            payload.insert("sampler".into(), json!(sampler));
            payload.insert("noiseSchedule".into(), json!(noise_schedule));
            payload.insert("steps".into(), json!(steps));
            payload.insert("scale".into(), json!(scale));
            payload.insert("cfgRescale".into(), json!(cfg_rescale));
            // 单次 NovelAI 请求固定 nSamples=1，多张图拆分为多条独立排队任务，遵守节流与防封控策略
            payload.insert("nSamples".into(), json!(1));
            payload.insert("characters".into(), characters);
            payload.insert("useCoords".into(), json!(use_coords));
            wb_prompt.attach_to_map(&mut payload);
            let base_seed = input.get("seed").and_then(Value::as_i64);

            let mut job_ids: Vec<String> = Vec::with_capacity(n_samples as usize);
            for i in 0..n_samples {
                let mut single = payload.clone();
                single.insert("nSamples".into(), json!(1));
                if let Some(s) = base_seed {
                    if s >= 0 {
                        single.insert("seed".into(), json!(s.saturating_add(i)));
                    }
                }
                match self.generation.enqueue(&Value::Object(single)) {
                    Ok(v) => {
                        let jid = v["id"].as_str().unwrap_or("").to_string();
                        if jid.is_empty() {
                            for prev in &job_ids {
                                let _ = self.generation.cancel(prev);
                            }
                            return Ok(ToolResult::error("提交局部重绘任务后未返回有效 jobId"));
                        }
                        job_ids.push(jid);
                    }
                    Err(e) => {
                        for prev in &job_ids {
                            let _ = self.generation.cancel(prev);
                        }
                        return Ok(ToolResult::error(format!("提交局部重绘任务失败：{e}")));
                    }
                }
            }
            let job_id = job_ids[0].clone();

            let started = Instant::now();
            loop {
                if invocation.context.abort.aborted() {
                    for jid in &job_ids {
                        let _ = self.generation.cancel(jid);
                    }
                    return Ok(ToolResult::error("局部重绘任务已被用户取消"));
                }
                if started.elapsed() > Duration::from_secs(JOB_TIMEOUT_SECS) {
                    for jid in &job_ids {
                        let _ = self.generation.cancel(jid);
                    }
                    return Ok(ToolResult::error(format!(
                        "局部重绘任务 {job_id} 等待超时（>{JOB_TIMEOUT_SECS}s）"
                    )));
                }

                let mut all_terminal = true;
                let mut items: Vec<Value> = Vec::new();
                let mut errors: Vec<String> = Vec::new();
                let mut cancelled_count = 0usize;

                for jid in &job_ids {
                    let Some(job) = self.generation.get_job(jid).ok().flatten() else {
                        errors.push(format!("局部重绘任务 {jid} 不存在"));
                        continue;
                    };
                    match job["status"].as_str().unwrap_or("") {
                        "done" | "completed" => {
                            if let Some(arr) = job["items"].as_array() {
                                items.extend(arr.iter().cloned());
                            }
                        }
                        "error" | "failed" => {
                            let msg = job["error"]
                                .as_str()
                                .unwrap_or("NovelAI 局部重绘失败")
                                .to_string();
                            errors.push(msg);
                        }
                        "cancelled" | "canceled" => {
                            cancelled_count += 1;
                        }
                        _ => {
                            all_terminal = false;
                        }
                    }
                }

                if all_terminal {
                    if items.is_empty() {
                        if let Some(first_err) = errors.first() {
                            return Ok(ToolResult::error(format!("局部重绘失败：{first_err}")));
                        }
                        if cancelled_count > 0 {
                            return Ok(ToolResult::error("局部重绘任务已取消"));
                        }
                        return Ok(ToolResult::error("局部重绘未返回成图"));
                    }

                    let mut attachments: Vec<AttachmentBytes> = Vec::new();
                    let mut out_items: Vec<Value> = Vec::new();
                    if let Some(ref preview_h) = mask_preview_hash {
                        out_items.push(json!({
                            "blobHash": preview_h,
                            "url": format!("{}/blobs/{preview_h}", assets::base()),
                            "width": src_w,
                            "height": src_h,
                            "label": "涂抹遮罩区域",
                        }));
                    }
                    for it in &items {
                        let Some(hash) = it["blobHash"].as_str() else {
                            continue;
                        };
                        let Some(raw_bytes) = self.kernel.blobs.get(hash) else {
                            continue;
                        };
                        let (att, w, h) = match prepare_image_bytes(&raw_bytes) {
                            Ok(v) => v,
                            Err(_) => (
                                AttachmentBytes {
                                    mime: "image/png".into(),
                                    bytes: raw_bytes,
                                    media_role: None,
                                    source_url: None,
                                },
                                src_w,
                                src_h,
                            ),
                        };
                        attachments.push(att);
                        out_items.push(json!({
                            "blobHash": hash,
                            "url": format!("{}/blobs/{hash}", assets::base()),
                            "width": w,
                            "height": h,
                            "seed": it["seed"],
                            "label": "重绘结果",
                        }));
                    }

                    let mut res_obj = json!({
                        "action": "inpaint",
                        "jobId": job_id,
                        "jobIds": job_ids,
                        "sourceBlobHash": src_hash,
                        "maskBlobHash": mask_hash,
                        "maskUrl": format!("{}/blobs/{mask_hash}", assets::base()),
                        "maskPreviewBlobHash": mask_preview_hash,
                        "maskPreviewUrl": mask_preview_hash.as_ref().map(|h| format!("{}/blobs/{h}", assets::base())),
                        "regionCount": regions.len(),
                        "inpaintStrength": inpaint_strength,
                        "count": items.len(),
                        "images": out_items,
                        "note": "局部重绘已完成（蒙版外原图像素已自动保留）。请直接审看返回的成品图确认效果。"
                    });
                    if !errors.is_empty() {
                        res_obj["partialErrors"] = json!(errors);
                    }

                        if let Some(target_album) = input
                            .get("save_to_album_id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let base_name = input
                                .get("save_name")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            let mut saved_ids = Vec::new();
                            let mut save_warnings = Vec::new();
                            for (idx, it) in items.iter().enumerate() {
                                let Some(hash) = it["blobHash"].as_str() else {
                                    continue;
                                };
                                let fname = base_name.map(|n| {
                                    if items.len() > 1 {
                                        format!("{}_{}", n.trim_end_matches(".png"), idx + 1)
                                    } else {
                                        n.to_string()
                                    }
                                });
                                match self.gallery.import_existing_blob(
                                    target_album,
                                    hash,
                                    fname.as_deref(),
                                    None,
                                ) {
                                    Ok(saved) => {
                                        if let Some(id) = saved["id"].as_str() {
                                            saved_ids.push(id.to_string());
                                            let label_name =
                                                saved["name"].as_str().unwrap_or("局部重绘");
                                            if let Some(sync) = &self.project_sync {
                                                sync.emit_agent_change(ProjectSyncChange {
                                                    kind: "artwork",
                                                    op: "archive",
                                                    album_id: Some(target_album.to_string()),
                                                    artwork_id: Some(id.to_string()),
                                                    summary: format!("局部重绘并归档「{label_name}」"),
                                                    ..Default::default()
                                                });
                                            }
                                            if let Some(rec) = &self.recorder {
                                                rec.record_ctx(
                                                    invocation.context,
                                                    TOOL_NAME,
                                                    "artwork_create",
                                                    format!("局部重绘并归档「{label_name}」"),
                                                    None,
                                                    Some(&json!({
                                                        "artworkId": id,
                                                        "albumId": target_album,
                                                        "blobHash": hash,
                                                        "name": label_name,
                                                    })),
                                                );
                                            }
                                        }
                                    }
                                    Err(e) => save_warnings.push(e.to_string()),
                                }
                            }
                            if let Some(obj) = res_obj.as_object_mut() {
                                obj.insert("savedAlbumId".into(), json!(target_album));
                                obj.insert("savedArtworkIds".into(), json!(saved_ids));
                                if !save_warnings.is_empty() {
                                    obj.insert("saveWarnings".into(), json!(save_warnings));
                                }
                            }
                        }

                        return Ok(ToolResult::ok_with_images(to_client(res_obj), attachments));
                    }

                    tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
                }
            })
        }
    }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rasterizes_rect_ellipse_and_polygon_masks() {
        let val = json!([
            { "shape": "rect", "box": [0.1, 0.1, 0.3, 0.3] },
            { "shape": "ellipse", "box": [0.5, 0.5, 0.9, 0.9] },
            { "shape": "polygon", "points": [[0.1, 0.6], [0.3, 0.6], [0.2, 0.8]] }
        ]);
        let regions = parse_mask_regions(Some(&val)).unwrap();
        assert_eq!(regions.len(), 3);

        let png = rasterize_mask_png(100, 100, &regions).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        // 矩形中心 (20, 20) 应为不透明白
        assert_eq!(img.get_pixel(20, 20)[3], 255);
        // 椭圆中心 (70, 70) 应为不透明白
        assert_eq!(img.get_pixel(70, 70)[3], 255);
        // 多边形内部 (20, 68) 应为不透明白
        assert_eq!(img.get_pixel(20, 68)[3], 255);
        // 空白角落 (2, 2) 应为透明
        assert_eq!(img.get_pixel(2, 2)[3], 0);

        // 遮罩叠加预览图应正确生成并高亮涂抹区域
        let src = DynamicImage::ImageRgba8(RgbaImage::from_pixel(100, 100, Rgba([100, 100, 100, 255])));
        let overlay_png = render_mask_overlay_png(&src, &png).unwrap();
        let overlay = image::load_from_memory(&overlay_png).unwrap().to_rgba8();
        // 涂抹区域中心偏红
        assert!(overlay.get_pixel(20, 20)[0] > overlay.get_pixel(20, 20)[1]);
        // 未涂抹区域略微压暗
        assert!(overlay.get_pixel(2, 2)[0] < 100);
    }

    #[test]
    fn rejects_invalid_regions() {
        assert!(parse_mask_regions(None).is_err());
        assert!(parse_mask_regions(Some(&json!([]))).is_err());
        assert!(parse_mask_regions(Some(&json!([{ "shape": "rect", "box": [0.5, 0.5, 0.2, 0.8] }]))).is_err());
        assert!(parse_mask_regions(Some(&json!([{ "shape": "polygon", "points": [[0.1, 0.1], [0.2, 0.2]] }]))).is_err());
    }
}
