//! 基于 ONNX Runtime (`ort`) 的本地漫画气泡检测器。
//!
//! 默认使用 `ogkalu/comic-text-and-bubble-detector` 的 INT8 量化 ONNX 模型（约 43.8 MB），
//! 首次调用时自动从国内镜像（hf-mirror）或 HuggingFace 官方下载并缓存在 `<data_dir>/models/`。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use image::imageops::FilterType;
use image::{DynamicImage, Rgba, RgbaImage};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use serde::Serialize;

use super::{BubbleBox, BubbleKind, TextDirection};

pub struct ComicModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub filename: &'static str,
    pub desc: &'static str,
    pub approx_bytes: u64,
    pub urls: &'static [&'static str],
}

pub const COMIC_MODELS: &[ComicModelSpec] = &[
    ComicModelSpec {
        id: "int8",
        name: "RT-DETR-v2 标准版 (INT8)",
        filename: "comic-bubble-detector-int8.onnx",
        desc: "精度高、漏检少，适合常规漫画与多格分镜（推荐）。",
        approx_bytes: 43_838_857,
        urls: &[
            "https://hf-mirror.com/ogkalu/comic-text-and-bubble-detector/resolve/main/detector_int8.onnx",
            "https://huggingface.co/ogkalu/comic-text-and-bubble-detector/resolve/main/detector_int8.onnx",
        ],
    },
    ComicModelSpec {
        id: "v4s_int8",
        name: "RT-DETR-v4 轻量版 (INT8)",
        filename: "comic-bubble-detector-v4s-int8.onnx",
        desc: "体积仅约 11 MB、CPU 推理更快，适合低配设备。",
        approx_bytes: 11_120_765,
        urls: &[
            "https://hf-mirror.com/ogkalu/comic-text-and-bubble-detector/resolve/main/detector-v4-s_int8.onnx",
            "https://huggingface.co/ogkalu/comic-text-and-bubble-detector/resolve/main/detector-v4-s_int8.onnx",
        ],
    },
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComicModelStatus {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub desc: String,
    pub approx_bytes: u64,
    pub installed: bool,
    pub size_bytes: u64,
    pub path: String,
}

const INPUT_SIZE: u32 = 640;
const MIN_MODEL_BYTES: u64 = 1_000_000;

struct CachedDetector {
    path: PathBuf,
    _env: Environment,
    session: Session,
}

static SESSION_CACHE: OnceLock<Mutex<Option<CachedDetector>>> = OnceLock::new();

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

pub fn find_model_spec(model_id: &str) -> &'static ComicModelSpec {
    COMIC_MODELS
        .iter()
        .find(|m| m.id == model_id)
        .unwrap_or(&COMIC_MODELS[0])
}

pub fn model_path_for(data_dir: &Path, model_id: &str) -> PathBuf {
    models_dir(data_dir).join(find_model_spec(model_id).filename)
}

pub fn list_models_status(data_dir: &Path) -> Vec<ComicModelStatus> {
    COMIC_MODELS
        .iter()
        .map(|spec| {
            let path = models_dir(data_dir).join(spec.filename);
            let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            ComicModelStatus {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                filename: spec.filename.to_string(),
                desc: spec.desc.to_string(),
                approx_bytes: spec.approx_bytes,
                installed: size_bytes >= MIN_MODEL_BYTES,
                size_bytes,
                path: path.to_string_lossy().into_owned(),
            }
        })
        .collect()
}

/// 删除指定的本地 ONNX 模型，并卸载已缓存的对应 ONNX Session。
pub fn delete_model(data_dir: &Path, model_id: &str) -> Result<bool, String> {
    let path = model_path_for(data_dir, model_id);
    if let Some(cache) = SESSION_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            if guard.as_ref().map(|c| c.path == path).unwrap_or(false) {
                *guard = None;
            }
        }
    }
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("删除模型文件失败：{e}"))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// 下载指定 ONNX 模型并原子落盘（若已存在则直接返回）。
pub async fn download_model(
    data_dir: &Path,
    model_id: &str,
    proxy_url: Option<&str>,
    no_proxy: bool,
) -> Result<PathBuf, String> {
    let spec = find_model_spec(model_id);
    let path = models_dir(data_dir).join(spec.filename);
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() >= MIN_MODEL_BYTES {
            return Ok(path);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建模型目录失败：{e}"))?;
    }

    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300));
    if no_proxy {
        builder = builder.no_proxy();
    } else if let Some(p) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(proxy) = reqwest::Proxy::all(p) {
            builder = builder.proxy(proxy);
        }
    }
    let client = builder
        .build()
        .map_err(|e| format!("初始化下载客户端失败：{e}"))?;

    let mut last_err = String::new();
    for url in spec.urls {
        match download_to_file(&client, url, &path).await {
            Ok(()) => return Ok(path),
            Err(e) => {
                last_err = format!("{url}: {e}");
            }
        }
    }
    Err(format!(
        "下载漫画气泡检测模型失败（可将模型手动放置到 {}）。最后错误：{}",
        path.display(),
        last_err
    ))
}

/// 确保指定本地 ONNX 模型存在；若 `auto_download` 为 false 且未安装则返回明确提示。
pub async fn ensure_model(
    data_dir: &Path,
    model_id: &str,
    auto_download: bool,
    proxy_url: Option<&str>,
    no_proxy: bool,
) -> Result<PathBuf, String> {
    let path = model_path_for(data_dir, model_id);
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() >= MIN_MODEL_BYTES {
            return Ok(path);
        }
    }
    if !auto_download {
        return Err(format!(
            "本地尚未安装漫画气泡检测模型（{}），请先到「设置 → 漫画」中下载模型。",
            find_model_spec(model_id).name
        ));
    }
    download_model(data_dir, model_id, proxy_url, no_proxy).await
}

async fn download_to_file(client: &reqwest::Client, url: &str, dest: &Path) -> Result<(), String> {
    let resp = client
        .get(url)
        .header("User-Agent", "Workbench-ComicDetector/1.0")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if (bytes.len() as u64) < MIN_MODEL_BYTES {
        return Err(format!("文件体积异常（仅 {} 字节）", bytes.len()));
    }
    let tmp = dest.with_extension("onnx.part");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写入临时模型文件失败：{e}"))?;
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(&tmp, dest).map_err(|e| format!("落盘模型文件失败：{e}"))?;
    Ok(())
}

/// 在给定图片上运行本地 ONNX 漫画对话框检测。
pub fn detect_bubbles(
    model_file: &Path,
    img: &DynamicImage,
    threshold: f32,
    include_free_text: bool,
) -> Result<Vec<BubbleBox>, String> {
    let rgb = img.to_rgb8();
    let (orig_w, orig_h) = rgb.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return Ok(Vec::new());
    }

    // 与 preprocessor_config.json 一致：双线性缩放到 640×640，/ 255.0，CHW 排布
    let resized = image::imageops::resize(&rgb, INPUT_SIZE, INPUT_SIZE, FilterType::Triangle);
    let plane = (INPUT_SIZE * INPUT_SIZE) as usize;
    let mut chw = vec![0.0f32; 3 * plane];
    for y in 0..INPUT_SIZE {
        for x in 0..INPUT_SIZE {
            let p = resized.get_pixel(x, y);
            let idx = (y * INPUT_SIZE + x) as usize;
            chw[idx] = p[0] as f32 / 255.0;
            chw[plane + idx] = p[1] as f32 / 255.0;
            chw[2 * plane + idx] = p[2] as f32 / 255.0;
        }
    }

    let cache = SESSION_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache
        .lock()
        .map_err(|_| "气泡检测器会话锁异常".to_string())?;
    let need_load = match guard.as_ref() {
        Some(c) => c.path != model_file,
        None => true,
    };
    if need_load {
        let env = ort::init()
            .with_name("workbench-comic-detector")
            .build()
            .map_err(|e| format!("初始化 ONNX Runtime 环境失败：{e}"))?;
        let session = Session::builder(&env)
            .map_err(|e| format!("创建 ONNX SessionBuilder 失败：{e}"))?
            .with_intra_threads(4)
            .map_err(|e| format!("设置 ONNX 线程数失败：{e}"))?
            .commit_from_file(model_file)
            .map_err(|e| format!("加载 ONNX 模型失败：{e}"))?;
        *guard = Some(CachedDetector {
            path: model_file.to_path_buf(),
            _env: env,
            session,
        });
    }
    let session = &mut guard.as_mut().expect("session just loaded").session;

    let input_names: Vec<String> = session
        .inputs()
        .iter()
        .map(|i| i.name().to_string())
        .collect();
    let image_input_name = input_names
        .iter()
        .find(|n| n.contains("image") || n.contains("pixel"))
        .cloned()
        .or_else(|| input_names.first().cloned())
        .unwrap_or_else(|| "images".to_string());
    let size_input_name = input_names
        .iter()
        .find(|n| n.contains("size"))
        .cloned();

    let image_tensor = Tensor::from_array((
        [1usize, 3, INPUT_SIZE as usize, INPUT_SIZE as usize],
        chw,
    ))
    .map_err(|e| format!("构造图像输入张量失败：{e}"))?;

    let outputs = if let Some(size_name) = size_input_name {
        let size_tensor =
            Tensor::from_array(([1usize, 2], vec![orig_w as i64, orig_h as i64]))
                .map_err(|e| format!("构造尺寸输入张量失败：{e}"))?;
        session
            .run(ort::inputs![
                image_input_name.as_str() => image_tensor,
                size_name.as_str() => size_tensor,
            ])
            .map_err(|e| format!("ONNX 推理失败：{e}"))?
    } else {
        session
            .run(ort::inputs![image_input_name.as_str() => image_tensor])
            .map_err(|e| format!("ONNX 推理失败：{e}"))?
    };

    let raw_dets = parse_rtdetr_outputs(&outputs, orig_w, orig_h, threshold)?;
    let mut bubbles = merge_and_sort_bubbles(raw_dets, orig_w, orig_h, include_free_text);
    for (idx, b) in bubbles.iter_mut().enumerate() {
        b.id = idx + 1;
    }
    Ok(bubbles)
}

#[derive(Debug, Clone)]
struct RawDet {
    kind: BubbleKind,
    score: f32,
    bbox: [f32; 4],
}

fn parse_rtdetr_outputs(
    outputs: &ort::session::SessionOutputs<'_>,
    orig_w: u32,
    orig_h: u32,
    threshold: f32,
) -> Result<Vec<RawDet>, String> {
    // 情况 1：带后处理的 3 输出（labels, boxes, scores）
    if outputs.len() >= 3 {
        let labels_val = outputs
            .get("labels")
            .unwrap_or(&outputs[0]);
        let boxes_val = outputs
            .get("boxes")
            .unwrap_or(&outputs[1]);
        let scores_val = outputs
            .get("scores")
            .unwrap_or(&outputs[2]);

        let labels: Vec<i64> = if let Ok((_, slice)) = labels_val.try_extract_tensor::<i64>() {
            slice.to_vec()
        } else if let Ok((_, slice)) = labels_val.try_extract_tensor::<i32>() {
            slice.iter().map(|&v| v as i64).collect()
        } else {
            return Err("无法解析 ONNX labels 输出张量".into());
        };
        let (_, boxes_slice) = boxes_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("无法解析 ONNX boxes 输出：{e}"))?;
        let (_, scores_slice) = scores_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("无法解析 ONNX scores 输出：{e}"))?;

        let count = labels
            .len()
            .min(scores_slice.len())
            .min(boxes_slice.len() / 4);
        let max_coord = boxes_slice
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        let normalized = max_coord <= 1.5;

        let mut out = Vec::new();
        for i in 0..count {
            let score = scores_slice[i];
            if score < threshold {
                continue;
            }
            let Some(kind) = BubbleKind::from_class_id(labels[i]) else {
                continue;
            };
            let mut x1 = boxes_slice[i * 4];
            let mut y1 = boxes_slice[i * 4 + 1];
            let mut x2 = boxes_slice[i * 4 + 2];
            let mut y2 = boxes_slice[i * 4 + 3];
            if normalized {
                x1 *= orig_w as f32;
                x2 *= orig_w as f32;
                y1 *= orig_h as f32;
                y2 *= orig_h as f32;
            }
            out.push(RawDet {
                kind,
                score,
                bbox: [x1, y1, x2, y2],
            });
        }
        return Ok(out);
    }

    // 情况 2：原始 2 输出（logits [1, Q, C] + pred_boxes [1, Q, 4] cxcywh 归一化）
    if outputs.len() >= 2 {
        let logits_val = outputs.get("logits").unwrap_or(&outputs[0]);
        let boxes_val = outputs.get("pred_boxes").unwrap_or(&outputs[1]);
        let (l_shape, logits) = logits_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("无法解析 ONNX logits 输出：{e}"))?;
        let (_, boxes) = boxes_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("无法解析 ONNX pred_boxes 输出：{e}"))?;
        let num_classes = *l_shape.last().unwrap_or(&3) as usize;
        let num_queries = logits.len() / num_classes.max(1);
        let mut out = Vec::new();
        for q in 0..num_queries {
            let mut best_c = 0usize;
            let mut best_s = 0.0f32;
            for c in 0..num_classes {
                let s = 1.0 / (1.0 + (-logits[q * num_classes + c]).exp());
                if s > best_s {
                    best_s = s;
                    best_c = c;
                }
            }
            if best_s < threshold {
                continue;
            }
            let Some(kind) = BubbleKind::from_class_id(best_c as i64) else {
                continue;
            };
            let cx = boxes[q * 4] * orig_w as f32;
            let cy = boxes[q * 4 + 1] * orig_h as f32;
            let bw = boxes[q * 4 + 2] * orig_w as f32;
            let bh = boxes[q * 4 + 3] * orig_h as f32;
            out.push(RawDet {
                kind,
                score: best_s,
                bbox: [cx - bw * 0.5, cy - bh * 0.5, cx + bw * 0.5, cy + bh * 0.5],
            });
        }
        return Ok(out);
    }

    Err(format!("不支持的 ONNX 模型输出数量：{}", outputs.len()))
}

fn iou(a: [u32; 4], b: [u32; 4]) -> f32 {
    let x1 = a[0].max(b[0]);
    let y1 = a[1].max(b[1]);
    let x2 = a[2].min(b[2]);
    let y2 = a[3].min(b[3]);
    if x2 <= x1 || y2 <= y1 {
        return 0.0;
    }
    let inter = (x2 - x1) as f32 * (y2 - y1) as f32;
    let area_a = (a[2] - a[0]) as f32 * (a[3] - a[1]) as f32;
    let area_b = (b[2] - b[0]) as f32 * (b[3] - b[1]) as f32;
    inter / (area_a + area_b - inter).max(1.0)
}

fn contains_center(outer: [u32; 4], inner: [u32; 4]) -> bool {
    let cx = (inner[0] + inner[2]) / 2;
    let cy = (inner[1] + inner[3]) / 2;
    cx >= outer[0] && cx <= outer[2] && cy >= outer[1] && cy <= outer[3]
}

fn clamp_box(raw: [f32; 4], w: u32, h: u32) -> Option<[u32; 4]> {
    let x1 = raw[0].round().clamp(0.0, w.saturating_sub(1) as f32) as u32;
    let y1 = raw[1].round().clamp(0.0, h.saturating_sub(1) as f32) as u32;
    let x2 = raw[2].round().clamp(0.0, w as f32) as u32;
    let y2 = raw[3].round().clamp(0.0, h as f32) as u32;
    if x2 <= x1 + 8 || y2 <= y1 + 8 {
        return None;
    }
    Some([x1, y1, x2, y2])
}

/// 合并重复检测与嵌套的 `text_bubble`（优先保留完整 `bubble` 框），并按日漫阅读顺序排序。
fn merge_and_sort_bubbles(
    mut raw: Vec<RawDet>,
    orig_w: u32,
    orig_h: u32,
    include_free_text: bool,
) -> Vec<BubbleBox> {
    raw.sort_by(|a, b| b.score.total_cmp(&a.score));

    let mut bubbles: Vec<BubbleBox> = Vec::new();
    let mut text_bubbles: Vec<BubbleBox> = Vec::new();
    let mut free_texts: Vec<BubbleBox> = Vec::new();

    for det in raw {
        let Some(bbox) = clamp_box(det.bbox, orig_w, orig_h) else {
            continue;
        };
        let bw = bbox[2] - bbox[0];
        let bh = bbox[3] - bbox[1];
        let suggested_direction = if bh as f32 >= bw as f32 * 0.95 {
            TextDirection::Vertical
        } else {
            TextDirection::Horizontal
        };
        let item = BubbleBox {
            id: 0,
            kind: det.kind,
            score: (det.score * 1000.0).round() / 1000.0,
            bbox,
            suggested_direction,
        };
        let bucket = match det.kind {
            BubbleKind::Bubble => &mut bubbles,
            BubbleKind::TextBubble => &mut text_bubbles,
            BubbleKind::TextFree => {
                if !include_free_text {
                    continue;
                }
                &mut free_texts
            }
        };
        if bucket.iter().any(|existing| iou(existing.bbox, bbox) > 0.55) {
            continue;
        }
        bucket.push(item);
    }

    // 若 text_bubble 的中心已落在某个 bubble 内，则不再重复列为一个独立框
    let mut final_list = bubbles;
    for tb in text_bubbles {
        if !final_list
            .iter()
            .any(|b| contains_center(b.bbox, tb.bbox) || iou(b.bbox, tb.bbox) > 0.45)
        {
            final_list.push(tb);
        }
    }
    for ft in free_texts {
        if !final_list
            .iter()
            .any(|b| contains_center(b.bbox, ft.bbox) || iou(b.bbox, ft.bbox) > 0.45)
        {
            final_list.push(ft);
        }
    }

    // 按漫画阅读顺序排序：先按大致行（纵坐标分桶，约 12% 图高），同排从右往左
    let row_band = (orig_h / 8).max(48);
    final_list.sort_by(|a, b| {
        let row_a = a.bbox[1] / row_band;
        let row_b = b.bbox[1] / row_band;
        row_a
            .cmp(&row_b)
            .then_with(|| b.bbox[0].cmp(&a.bbox[0]))
            .then_with(|| a.bbox[1].cmp(&b.bbox[1]))
    });
    final_list
}

/// 在原图副本上绘制带红框和 `#1, #2, ...` 编号标签的标注图，便于 Agent 视觉定位每个气泡。
pub fn draw_annotated_preview(img: &DynamicImage, bubbles: &[BubbleBox]) -> RgbaImage {
    let mut canvas = img.to_rgba8();
    let (w, h) = canvas.dimensions();
    let red = Rgba([235, 48, 48, 255]);
    let badge_bg = Rgba([220, 38, 38, 235]);
    let white = Rgba([255, 255, 255, 255]);

    for b in bubbles {
        let [x1, y1, x2, y2] = b.bbox;
        let thick = 3u32;
        for t in 0..thick {
            for x in x1..x2.min(w) {
                if y1 + t < h {
                    canvas.put_pixel(x, y1 + t, red);
                }
                if y2 > t && y2 - 1 - t < h {
                    canvas.put_pixel(x, y2 - 1 - t, red);
                }
            }
            for y in y1..y2.min(h) {
                if x1 + t < w {
                    canvas.put_pixel(x1 + t, y, red);
                }
                if x2 > t && x2 - 1 - t < w {
                    canvas.put_pixel(x2 - 1 - t, y, red);
                }
            }
        }
        // 在框左上角绘制醒目的编号徽章
        let label = format!("#{}", b.id);
        let scale = 3u32;
        let badge_w = (label.len() as u32) * (6 * scale) + 10;
        let badge_h = 7 * scale + 10;
        let bx = x1.min(w.saturating_sub(badge_w));
        let by = y1.saturating_sub(badge_h).max(0);
        for y in by..(by + badge_h).min(h) {
            for x in bx..(bx + badge_w).min(w) {
                canvas.put_pixel(x, y, badge_bg);
            }
        }
        draw_bitmap_label(&mut canvas, &label, bx + 5, by + 5, scale, white);
    }
    canvas
}

/// 极简 5×7 点阵字体，用于在标注图上画 `#0-9` 编号（零字体依赖）。
fn draw_bitmap_label(
    canvas: &mut RgbaImage,
    text: &str,
    mut x: u32,
    y: u32,
    scale: u32,
    color: Rgba<u8>,
) {
    let (w, h) = canvas.dimensions();
    for ch in text.chars() {
        let glyph = bitmap_5x7(ch);
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if (bits >> (4 - col)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = x + col * scale + sx;
                            let py = y + (row_idx as u32) * scale + sy;
                            if px < w && py < h {
                                canvas.put_pixel(px, py, color);
                            }
                        }
                    }
                }
            }
        }
        x += 6 * scale;
    }
}

fn bitmap_5x7(ch: char) -> [u8; 7] {
    match ch {
        '#' => [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010],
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
        _ => [0; 7],
    }
}
