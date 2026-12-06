//! 手绘日漫级矢量抗锯齿漫画气泡绘制引擎（纯 Rust 渲染）与归一化坐标网格辅助图。
//!
//! 支持 5 种漫画气泡样式：
//! - `speech`：微有机手绘超椭圆对话气泡 + 平滑弯曲尖尾 + 柔和投影
//! - `shout`：日漫内凹弧线锋利爆炸气泡（22 个宽窄长短错落尖刺 + 向内深凹贝塞尔弧线）
//! - `flash`：日漫海胆闪光集中线喊叫泡（`ウニフラッシュ`，56 根放射针刺 + 亮白核心）
//! - `monologue`：日漫柔雾羽化内心独白/思考泡（无硬边多层有机羽化白雾）
//! - `narration`：微圆角黑边旁白方框 + 柔和投影

use std::f32::consts::PI;

use ab_glyph::FontArc;
use image::{DynamicImage, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use super::typesetter::{measure_typeset_block, normalize_comic_text, render_typeset_exact};
use super::{TextDirection, TypesetSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleStyle {
    Speech,
    Shout,
    Flash,
    Monologue,
    Narration,
}

#[derive(Debug, Clone)]
pub struct DrawBubbleSpec {
    /// 气泡中心归一化坐标 `(0.0..1.0, 0.0..1.0)`。
    pub cx: f32,
    pub cy: f32,
    /// 可选气泡归一化宽高；为 `None` 时根据台词字数与排版方向自动计算紧凑协调的尺寸。
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// 可选尾巴指向的归一化坐标（如说话人嘴部附近）。
    pub tail: Option<(f32, f32)>,
    pub style: BubbleStyle,
    pub text: String,
    pub direction: TextDirection,
    pub fill_color: [u8; 3],
    pub border_color: [u8; 3],
    pub text_color: Option<[u8; 3]>,
    pub font_size: Option<f32>,
    pub stroke: bool,
    /// 为 `true` 时严格按用户拖拽指定的 `width` / `height` 绘制外框（不触发 AI 自动收紧护栏）。
    pub exact_size: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DrawnBubbleInfo {
    pub bbox: [u32; 4],
    pub style: BubbleStyle,
    pub direction: TextDirection,
    pub font_size: f32,
    pub text: String,
}

fn pseudo_rng(n: usize, seed: f32) -> f32 {
    let x = ((n as f32) * 127.1 + seed * 311.7).sin() * 43758.5453;
    x - x.floor()
}

fn spec_seed(spec: &DrawBubbleSpec) -> f32 {
    let mut h: u32 = 2166136261;
    for b in spec.text.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    h ^= (spec.cx * 1000.0) as u32;
    h ^= ((spec.cy * 1000.0) as u32).rotate_left(13);
    (h % 997) as f32 + 1.0
}

/// 根据文字实际排版宽高 `(tw, th)`、排版方向与气泡样式，反推紧凑贴合的气泡外框像素宽高 `(bw, bh)`。
/// 保证文字在超椭圆/爆炸泡/方框内部视觉占比饱满（~72%–80%）且四角绝不撞边。
fn wrap_bubble_around_text(
    tw: f32,
    th: f32,
    fs: f32,
    direction: TextDirection,
    style: BubbleStyle,
) -> (f32, f32) {
    match style {
        BubbleStyle::Narration => (tw + fs * 1.15, th + fs * 0.95),
        BubbleStyle::Speech | BubbleStyle::Monologue => match direction {
            TextDirection::Vertical => (tw * 1.46 + fs * 0.96, th * 1.30 + fs * 1.25),
            TextDirection::Horizontal => (tw * 1.26 + fs * 0.85, th * 1.42 + fs * 0.80),
        },
        BubbleStyle::Shout | BubbleStyle::Flash => (tw * 1.54 + fs * 0.95, th * 1.54 + fs * 0.95),
    }
}

/// 由允许的气泡最大外框 `(cap_w, cap_h)` 反算可用于文字排版的最大内容区 `(avail_w, avail_h)`。
fn available_text_box(
    cap_w: f32,
    cap_h: f32,
    fs: f32,
    direction: TextDirection,
    style: BubbleStyle,
) -> (f32, f32) {
    match style {
        BubbleStyle::Narration => (
            (cap_w - fs * 1.15).max(fs),
            (cap_h - fs * 0.95).max(fs),
        ),
        BubbleStyle::Speech | BubbleStyle::Monologue => match direction {
            TextDirection::Vertical => (
                ((cap_w - fs * 0.96) / 1.46).max(fs),
                ((cap_h - fs * 1.25) / 1.30).max(fs),
            ),
            TextDirection::Horizontal => (
                ((cap_w - fs * 0.85) / 1.26).max(fs),
                ((cap_h - fs * 0.80) / 1.42).max(fs),
            ),
        },
        BubbleStyle::Shout | BubbleStyle::Flash => (
            ((cap_w - fs * 0.95) / 1.54).max(fs),
            ((cap_h - fs * 0.95) / 1.54).max(fs),
        ),
    }
}

/// 以字定泡：先按图幅确定全页统一的漫画基准字号，再结合实际文字排版尺寸反推紧凑贴合的气泡外框。
/// 即使模型传入过大的 `width`/`height` 或过小的 `font_size`，也会自动收紧气泡并维持饱满易读字号，
/// 彻底消除「巨大椭圆里缩着一小团蚂蚁字」的问题。
fn fit_bubble_and_font(
    font: &FontArc,
    spec: &DrawBubbleSpec,
    img_w: u32,
    img_h: u32,
) -> (f32, f32, f32, f32, f32) {
    let min_side = img_w.min(img_h) as f32;
    let mut base_fs = (min_side * 0.030).clamp(20.0, 38.0);
    if matches!(spec.style, BubbleStyle::Shout | BubbleStyle::Flash) {
        base_fs *= 1.15;
    }

    let target_fs = match spec.font_size {
        Some(req) => req.clamp((base_fs * 0.82).max(17.0), (base_fs * 1.65).min(64.0)),
        None => base_fs,
    };

    let style_cap_mul = if matches!(spec.style, BubbleStyle::Shout | BubbleStyle::Flash) {
        1.14
    } else {
        1.0
    };
    let (default_cap_w, default_cap_h) = match spec.direction {
        TextDirection::Vertical => (
            img_w as f32 * 0.36 * style_cap_mul,
            img_h as f32 * 0.38 * style_cap_mul,
        ),
        TextDirection::Horizontal => (
            img_w as f32 * 0.46 * style_cap_mul,
            img_h as f32 * 0.30 * style_cap_mul,
        ),
    };
    let cap_w = if spec.exact_size {
        spec.width
            .map(|w| (w.clamp(0.06, 0.92) * img_w as f32).max(48.0))
            .unwrap_or(default_cap_w)
            .min(img_w as f32 * 0.94)
    } else {
        spec.width
            .map(|w| (w.clamp(0.10, 0.72) * img_w as f32).max(target_fs * 3.0))
            .unwrap_or(default_cap_w)
            .min(img_w as f32 * 0.78)
    };
    let cap_h = if spec.exact_size {
        spec.height
            .map(|h| (h.clamp(0.05, 0.92) * img_h as f32).max(42.0))
            .unwrap_or(default_cap_h)
            .min(img_h as f32 * 0.94)
    } else {
        spec.height
            .map(|h| (h.clamp(0.08, 0.72) * img_h as f32).max(target_fs * 2.8))
            .unwrap_or(default_cap_h)
            .min(img_h as f32 * 0.78)
    };

    let normalized = normalize_comic_text(&spec.text);
    let has_manual_breaks = normalized.contains('\n');
    let char_count = normalized.chars().filter(|c| !c.is_whitespace()).count().max(1);

    let mut chosen: Option<(f32, f32, f32, f32, f32)> = None;
    let min_fs = 15.0f32;
    let mut fs = target_fs.round().max(min_fs);

    while fs >= min_fs {
        let (avail_w, avail_h) = available_text_box(cap_w, cap_h, fs, spec.direction, spec.style);

        // 若模型未手动换行（且非用户手动拖拽尺寸），按日漫习惯引导合理的单列/单行字数
        let (layout_w, layout_h) = if !has_manual_breaks && !spec.exact_size {
            match spec.direction {
                TextDirection::Vertical => {
                    let ideal_per_col = if char_count <= 5 {
                        char_count.max(3)
                    } else if char_count <= 12 {
                        6
                    } else if char_count <= 22 {
                        8
                    } else if char_count <= 36 {
                        10
                    } else {
                        12
                    };
                    let ideal_h = (ideal_per_col as f32 - 1.0) * (fs * 1.04) + fs + 2.0;
                    (avail_w, avail_h.min(ideal_h))
                }
                TextDirection::Horizontal => {
                    let ideal_per_line = if char_count <= 6 {
                        char_count.max(4)
                    } else if char_count <= 14 {
                        7
                    } else if char_count <= 24 {
                        8
                    } else {
                        10
                    };
                    let ideal_w = ideal_per_line as f32 * fs + 2.0;
                    (avail_w.min(ideal_w), avail_h)
                }
            }
        } else {
            (avail_w, avail_h)
        };

        let (tw, th) = measure_typeset_block(font, &spec.text, spec.direction, fs, layout_w, layout_h);
        let (fit_w, fit_h) = wrap_bubble_around_text(tw, th, fs, spec.direction, spec.style);

        if fit_w <= cap_w + 1.0 && fit_h <= cap_h + 1.0 {
            chosen = Some((fs, fit_w, fit_h, tw, th));
            break;
        }
        fs -= 1.0;
    }

    let (best_fs, mut bw, mut bh, tw, th) = chosen.unwrap_or_else(|| {
        let (avail_w, avail_h) =
            available_text_box(cap_w, cap_h, min_fs, spec.direction, spec.style);
        let (tw, th) =
            measure_typeset_block(font, &spec.text, spec.direction, min_fs, avail_w, avail_h);
        let (fit_w, fit_h) = wrap_bubble_around_text(tw, th, min_fs, spec.direction, spec.style);
        (min_fs, fit_w.min(img_w as f32 * 0.84), fit_h.min(img_h as f32 * 0.84), tw, th)
    });

    if spec.exact_size {
        if let Some(w) = spec.width {
            bw = (w.clamp(0.06, 0.92) * img_w as f32).max(48.0);
        }
        if let Some(h) = spec.height {
            bh = (h.clamp(0.05, 0.92) * img_h as f32).max(42.0);
        }
        return (best_fs, bw, bh, tw, th);
    }

    // 柔和下限与极端长宽比护栏（既不压成针状，也绝不无端拉成巨无霸空椭圆）
    let min_w = (best_fs * 2.5).max(68.0);
    let min_h = (best_fs * 2.3).max(62.0);
    bw = bw.max(min_w);
    bh = bh.max(min_h);

    if spec.style != BubbleStyle::Narration {
        if bw > bh * 2.65 {
            bh = (bw / 2.65).min(cap_h.max(bh));
        } else if bh > bw * 2.55 {
            bw = (bh / 2.55).min(cap_w.max(bw));
        }
    }

    (best_fs, bw, bh, tw, th)
}

/// 在图片上绘制单个漫画气泡并嵌入中文台词，返回实际绘制边界框与字号。
pub fn draw_bubble_and_typeset(
    img: &mut RgbaImage,
    font: &FontArc,
    spec: &DrawBubbleSpec,
) -> DrawnBubbleInfo {
    let (img_w, img_h) = img.dimensions();
    let (best_fs, bw, bh, tw, th) = fit_bubble_and_font(font, spec, img_w, img_h);

    let rx = bw * 0.5;
    let ry = bh * 0.5;
    let cx = (spec.cx.clamp(0.04, 0.96) * img_w as f32)
        .clamp(rx + 8.0, (img_w as f32 - rx - 8.0).max(rx));
    let cy = (spec.cy.clamp(0.04, 0.96) * img_h as f32)
        .clamp(ry + 8.0, (img_h as f32 - ry - 8.0).max(ry));

    let border_px = (img_w.min(img_h) as f32 * 0.0036).clamp(2.4, 4.2);
    let tail_px = spec
        .tail
        .map(|(tx, ty)| (tx.clamp(0.0, 1.0) * img_w as f32, ty.clamp(0.0, 1.0) * img_h as f32));
    let seed = spec_seed(spec);

    match spec.style {
        BubbleStyle::Speech => {
            render_speech_bubble(
                img,
                cx,
                cy,
                rx,
                ry,
                tail_px,
                border_px,
                spec.fill_color,
                spec.border_color,
                seed,
            );
        }
        BubbleStyle::Shout => {
            render_shout_concave(
                img,
                cx,
                cy,
                rx,
                ry,
                border_px,
                spec.fill_color,
                spec.border_color,
                seed,
            );
        }
        BubbleStyle::Flash => {
            render_uni_flash(
                img,
                cx,
                cy,
                rx,
                ry,
                spec.fill_color,
                spec.border_color,
                seed,
            );
        }
        BubbleStyle::Monologue => {
            render_soft_monologue(img, cx, cy, rx, ry, spec.fill_color, seed);
        }
        BubbleStyle::Narration => {
            render_narration_box(
                img,
                cx,
                cy,
                rx,
                ry,
                border_px,
                spec.fill_color,
                spec.border_color,
            );
        }
    }

    let x1 = (cx - rx).round().clamp(0.0, img_w.saturating_sub(1) as f32) as u32;
    let y1 = (cy - ry).round().clamp(0.0, img_h.saturating_sub(1) as f32) as u32;
    let x2 = (cx + rx).round().clamp(0.0, img_w as f32) as u32;
    let y2 = (cy + ry).round().clamp(0.0, img_h as f32) as u32;

    // 使用拟合出的文字块尺寸在气泡正中构造精确文本框（+4px 抗浮点舍入余量），不再做二次缩框
    let half_tw = (tw * 0.5 + 2.0).min(rx * 0.92);
    let half_th = (th * 0.5 + 2.0).min(ry * 0.92);
    let tx1 = (cx - half_tw).floor().clamp(x1 as f32, (x2.saturating_sub(8)) as f32) as u32;
    let ty1 = (cy - half_th).floor().clamp(y1 as f32, (y2.saturating_sub(8)) as f32) as u32;
    let tx2 = (cx + half_tw).ceil().clamp((tx1 + 8) as f32, x2 as f32) as u32;
    let ty2 = (cy + half_th).ceil().clamp((ty1 + 8) as f32, y2 as f32) as u32;
    let text_bbox = [tx1, ty1, tx2, ty2];

    let fill_luma = (spec.fill_color[0] as u32 * 299
        + spec.fill_color[1] as u32 * 587
        + spec.fill_color[2] as u32 * 114)
        / 1000;
    let text_color = spec.text_color.unwrap_or_else(|| {
        if fill_luma < 90 {
            [248, 248, 248]
        } else {
            [20, 20, 20]
        }
    });

    let ts = TypesetSpec {
        bbox: text_bbox,
        text: spec.text.clone(),
        direction: spec.direction,
        clean: false,
        font_size: Some(best_fs),
        color: Some(text_color),
        stroke: spec.stroke,
    };
    let used_size = render_typeset_exact(img, font, &ts);

    DrawnBubbleInfo {
        bbox: [x1, y1, x2, y2],
        style: spec.style,
        direction: spec.direction,
        font_size: used_size,
        text: spec.text.clone(),
    }
}

fn blend_rgba(dst: &mut Rgba<u8>, color: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.004 {
        return;
    }
    let inv = 1.0 - a;
    *dst = Rgba([
        (dst[0] as f32 * inv + color[0] as f32 * a).round().clamp(0.0, 255.0) as u8,
        (dst[1] as f32 * inv + color[1] as f32 * a).round().clamp(0.0, 255.0) as u8,
        (dst[2] as f32 * inv + color[2] as f32 * a).round().clamp(0.0, 255.0) as u8,
        255,
    ]);
}

fn paint_sdf(
    img: &mut RgbaImage,
    min_x: i32,
    min_y: i32,
    max_x: i32,
    max_y: i32,
    border_px: f32,
    fill: [u8; 3],
    border: [u8; 3],
    with_shadow: bool,
    sdf: impl Fn(f32, f32) -> f32,
) {
    let (w, h) = img.dimensions();
    let pad = if with_shadow { 9i32 } else { 2i32 };
    let x0 = (min_x - pad).max(0) as u32;
    let y0 = (min_y - pad).max(0) as u32;
    let x1 = (max_x + pad).min(w as i32 - 1).max(0) as u32;
    let y1 = (max_y + pad).min(h as i32 - 1).max(0) as u32;

    for y in y0..=y1 {
        for x in x0..=x1 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let d = sdf(fx, fy);
            let px = img.get_pixel_mut(x, y);

            if with_shadow && d > border_px - 0.5 {
                let ds = sdf(fx - 2.0, fy - 3.0) - border_px;
                if ds < 7.0 {
                    let t = (1.0 - (ds.max(0.0) / 7.0)).powi(2);
                    blend_rgba(px, [0, 0, 0], t * 0.16);
                }
            }
            if d > border_px + 1.0 {
                continue;
            }
            let outer_a = (border_px + 0.6 - d).clamp(0.0, 1.0);
            let fill_a = (0.5 - d).clamp(0.0, 1.0);
            if fill_a >= 0.995 {
                *px = Rgba([fill[0], fill[1], fill[2], 255]);
            } else if outer_a > 0.005 {
                let c = [
                    (border[0] as f32 * (1.0 - fill_a) + fill[0] as f32 * fill_a) as u8,
                    (border[1] as f32 * (1.0 - fill_a) + fill[1] as f32 * fill_a) as u8,
                    (border[2] as f32 * (1.0 - fill_a) + fill[2] as f32 * fill_a) as u8,
                ];
                blend_rgba(px, c, outer_a);
            }
        }
    }
}

fn poly_bounds(poly: &[(f32, f32)], pad: f32) -> (i32, i32, i32, i32) {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for &(x, y) in poly {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    (
        (min_x - pad).floor() as i32,
        (min_y - pad).floor() as i32,
        (max_x + pad).ceil() as i32,
        (max_y + pad).ceil() as i32,
    )
}

/// 精确任意简单多边形 SDF（Inigo Quilez 公式）。
fn sd_polygon(px: f32, py: f32, poly: &[(f32, f32)]) -> f32 {
    let n = poly.len();
    let mut d = (px - poly[0].0).powi(2) + (py - poly[0].1).powi(2);
    let mut s = 1.0f32;
    let mut j = n - 1;
    for i in 0..n {
        let vi = poly[i];
        let vj = poly[j];
        let ex = vj.0 - vi.0;
        let ey = vj.1 - vi.1;
        let wx = px - vi.0;
        let wy = py - vi.1;
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey).max(1e-6)).clamp(0.0, 1.0);
        let bx = wx - ex * t;
        let by = wy - ey * t;
        d = d.min(bx * bx + by * by);

        let c1 = py >= vi.1;
        let c2 = py < vj.1;
        let c3 = ex * wy > ey * wx;
        if (c1 && c2 && c3) || (!c1 && !c2 && !c3) {
            s = -s;
        }
        j = i;
    }
    s * d.sqrt()
}

fn sample_quad_bezier(
    out: &mut Vec<(f32, f32)>,
    p0: (f32, f32),
    ctrl: (f32, f32),
    p1: (f32, f32),
    segs: usize,
) {
    for k in 1..=segs {
        let t = k as f32 / segs as f32;
        let u = 1.0 - t;
        out.push((
            u * u * p0.0 + 2.0 * u * t * ctrl.0 + t * t * p1.0,
            u * u * p0.1 + 2.0 * u * t * ctrl.1 + t * t * p1.1,
        ));
    }
}

/// 1. 手绘日漫卵形对话气泡 + 笔压墨线 + 无缝尖锐微弯漫画尾
#[allow(clippy::too_many_arguments)]
fn render_speech_bubble(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    tail: Option<(f32, f32)>,
    border_px: f32,
    fill: [u8; 3],
    border: [u8; 3],
    seed: f32,
) {
    // 日漫经典竖长卵圆（p=2.04 避免生硬方感），叠加极柔和的手绘有机弧度
    let pt_on_oval = |a: f32| -> (f32, f32) {
        let ca = a.cos();
        let sa = a.sin();
        let p = 2.04f32;
        let r = (ca.abs().powf(p) + sa.abs().powf(p)).powf(-1.0 / p);
        let wobble = 1.0
            + 0.006 * (a * 2.0 + seed).sin()
            + 0.004 * (a * 3.0 - seed * 0.7).cos();
        (cx + rx * r * wobble * ca, cy + ry * r * wobble * sa)
    };

    let tail_ang = tail.and_then(|(tx, ty)| {
        let dist = (tx - cx).hypot(ty - cy);
        if dist < rx.min(ry) * 0.72 {
            None
        } else {
            Some(((ty - cy) / ry.max(1.0)).atan2((tx - cx) / rx.max(1.0)))
        }
    });

    let steps = 112usize;
    let mut poly: Vec<(f32, f32)> = Vec::with_capacity(steps + 32);
    let mut tip_opt: Option<(f32, f32)> = None;

    if let (Some(ta), Some((tx, ty))) = (tail_ang, tail) {
        // 小巧精致的日漫经典尖尾；从 ta + half_span 单调扫一圈回 ta - half_span，避免 ±PI 接缝跳变
        let tail_half_span = 0.082f32;
        let start_a = ta + tail_half_span;
        let sweep = 2.0 * PI - 2.0 * tail_half_span;
        for i in 0..=steps {
            let a = start_a + (i as f32 / steps as f32) * sweep;
            poly.push(pt_on_oval(a));
        }

        let p_end = pt_on_oval(ta - tail_half_span);
        let p_start = pt_on_oval(ta + tail_half_span);
        let mid = ((p_start.0 + p_end.0) * 0.5, (p_start.1 + p_end.1) * 0.5);
        let vx = tx - mid.0;
        let vy = ty - mid.1;
        let dist = vx.hypot(vy).max(1.0);
        let max_len = (rx.min(ry) * 0.42).clamp(18.0, 34.0);
        let min_len = (rx.min(ry) * 0.22).clamp(14.0, 24.0);
        let len = dist.clamp(min_len, max_len);
        let ux = vx / dist;
        let uy = vy / dist;
        let tip = (mid.0 + ux * len, mid.1 + uy * len);
        tip_opt = Some(tip);

        // 让尾部两侧向内优雅收尖，形成小巧锋利的微弯漫画尖嘴
        let perp = (-uy, ux);
        let curve = len * 0.09;
        let c1 = (
            p_end.0 * 0.55 + tip.0 * 0.45 + perp.0 * curve,
            p_end.1 * 0.55 + tip.1 * 0.45 + perp.1 * curve,
        );
        let c2 = (
            p_start.0 * 0.55 + tip.0 * 0.45 + perp.0 * (curve * 0.35),
            p_start.1 * 0.55 + tip.1 * 0.45 + perp.1 * (curve * 0.35),
        );
        sample_quad_bezier(&mut poly, p_end, c1, tip, 12);
        sample_quad_bezier(&mut poly, tip, c2, p_start, 12);
    } else {
        for i in 0..steps {
            let a = -PI + (i as f32 / steps as f32) * 2.0 * PI;
            poly.push(pt_on_oval(a));
        }
    }

    let (min_x, min_y, max_x, max_y) = poly_bounds(&poly, border_px * 1.4 + 4.0);
    let (w, h) = img.dimensions();
    let pad = 3i32;
    let x0 = (min_x - pad).max(0) as u32;
    let y0 = (min_y - pad).max(0) as u32;
    let x1 = (max_x + pad).min(w as i32 - 1).max(0) as u32;
    let y1 = (max_y + pad).min(h as i32 - 1).max(0) as u32;

    // 干净无阴影的日漫墨线渲染，带轻微 G 笔笔压粗细变化并在尾尖自然收细
    for y in y0..=y1 {
        for x in x0..=x1 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let d = sd_polygon(fx, fy, &poly);
            if d > border_px * 1.35 + 1.0 {
                continue;
            }
            let ang = (fy - cy).atan2(fx - cx);
            let pressure =
                1.0 + 0.13 * (ang * 2.0 + seed).sin() + 0.07 * (ang * 3.0 - seed).cos();
            let tip_taper = if let Some((tx, ty)) = tip_opt {
                let dt = (fx - tx).hypot(fy - ty);
                0.68 + 0.32 * (dt / (border_px * 6.0)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let local_border = (border_px * pressure * tip_taper).max(1.5);
            if d > local_border + 1.0 {
                continue;
            }
            let px = img.get_pixel_mut(x, y);
            let outer_a = (local_border + 0.55 - d).clamp(0.0, 1.0);
            let fill_a = (0.45 - d).clamp(0.0, 1.0);
            let fill_opacity = 0.84f32;
            if fill_a >= 0.995 {
                blend_rgba(px, fill, fill_opacity);
            } else if outer_a > 0.005 {
                // 保持外框墨线 100% 实色清晰，仅内部填充区域带日漫半透通透感
                let border_a = (outer_a - fill_a).clamp(0.0, 1.0);
                let eff_fill_a = fill_a * fill_opacity;
                let total_a = (border_a + eff_fill_a).clamp(0.0, 1.0);
                if total_a > 0.004 {
                    let c = [
                        ((border[0] as f32 * border_a + fill[0] as f32 * eff_fill_a) / total_a)
                            .round()
                            .clamp(0.0, 255.0) as u8,
                        ((border[1] as f32 * border_a + fill[1] as f32 * eff_fill_a) / total_a)
                            .round()
                            .clamp(0.0, 255.0) as u8,
                        ((border[2] as f32 * border_a + fill[2] as f32 * eff_fill_a) / total_a)
                            .round()
                            .clamp(0.0, 255.0) as u8,
                    ];
                    blend_rgba(px, c, total_a);
                }
            }
        }
    }
}

/// 2. 日漫内凹弧线锋利爆炸喊叫气泡（ギザフキダシ）
#[allow(clippy::too_many_arguments)]
fn render_shout_concave(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    border_px: f32,
    fill: [u8; 3],
    border: [u8; 3],
    seed: f32,
) {
    let count = 22usize;
    let mut weights = Vec::with_capacity(count);
    let mut sum = 0.0f32;
    for i in 0..count {
        let w = 0.62 + pseudo_rng(i * 3 + 1, seed) * 0.78;
        weights.push(w);
        sum += w;
    }
    let mut angles = Vec::with_capacity(count);
    let mut acc = 0.0f32;
    for w in weights {
        angles.push((acc / sum) * 2.0 * PI);
        acc += w;
    }

    let min_r = rx.min(ry);
    let tips: Vec<(f32, f32, f32)> = angles
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            let bx = cx + rx * a.cos();
            let by = cy + ry * a.sin();
            let nx0 = a.cos() / rx.max(1.0);
            let ny0 = a.sin() / ry.max(1.0);
            let nl = nx0.hypot(ny0).max(1e-6);
            let nx = nx0 / nl;
            let ny = ny0 / nl;
            let is_major = i % 3 == 0;
            let len = min_r
                * if is_major {
                    0.36 + pseudo_rng(i * 5, seed) * 0.22
                } else {
                    0.16 + pseudo_rng(i * 7, seed) * 0.14
                };
            let tang = (pseudo_rng(i * 11, seed) - 0.5) * 0.18;
            let dx = nx - ny * tang;
            let dy = ny + nx * tang;
            (bx + dx * len, by + dy * len, a)
        })
        .collect();

    let mut poly: Vec<(f32, f32)> = Vec::with_capacity(count * 7);
    for i in 0..count {
        let cur = tips[i];
        let nxt = tips[(i + 1) % count];
        let mid_a = if i == count - 1 {
            (cur.2 + nxt.2 + 2.0 * PI) * 0.5
        } else {
            (cur.2 + nxt.2) * 0.5
        };
        let depth = 0.86 + pseudo_rng(i * 13, seed) * 0.08;
        let ctrl = (cx + rx * depth * mid_a.cos(), cy + ry * depth * mid_a.sin());
        sample_quad_bezier(&mut poly, (cur.0, cur.1), ctrl, (nxt.0, nxt.1), 6);
    }

    let (min_x, min_y, max_x, max_y) = poly_bounds(&poly, border_px + 4.0);
    paint_sdf(img, min_x, min_y, max_x, max_y, border_px, fill, border, true, |px, py| {
        sd_polygon(px, py, &poly)
    });
}

/// 3. 日漫海胆闪光集中线喊叫泡（ウニフラッシュ）
#[allow(clippy::too_many_arguments)]
fn render_uni_flash(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    fill: [u8; 3],
    border: [u8; 3],
    seed: f32,
) {
    let rays = 56usize;
    let min_r = rx.min(ry);

    // 外围 56 根锋利针刺（逐根三角形抗锯齿光栅化）
    for i in 0..rays {
        let a = (i as f32 / rays as f32) * 2.0 * PI + (pseudo_rng(i * 17, seed) - 0.5) * 0.05;
        let ca = a.cos();
        let sa = a.sin();
        let nx0 = ca / rx.max(1.0);
        let ny0 = sa / ry.max(1.0);
        let nl = nx0.hypot(ny0).max(1e-6);
        let nx = nx0 / nl;
        let ny = ny0 / nl;
        let tx = -ny;
        let ty = nx;

        let base_x = cx + rx * 0.92 * ca;
        let base_y = cy + ry * 0.92 * sa;
        let is_long = i % 4 == 0;
        let len = min_r
            * if is_long {
                0.42 + pseudo_rng(i * 23, seed) * 0.28
            } else {
                0.15 + pseudo_rng(i * 19, seed) * 0.16
            };
        let half_w = if is_long { 2.6 } else { 1.6 };
        let tri = [
            (base_x + tx * half_w, base_y + ty * half_w),
            (base_x + nx * len, base_y + ny * len),
            (base_x - tx * half_w, base_y - ty * half_w),
        ];
        let (min_x, min_y, max_x, max_y) = poly_bounds(&tri, 2.0);
        paint_sdf(img, min_x, min_y, max_x, max_y, 0.5, border, border, false, |px, py| {
            sd_polygon(px, py, &tri)
        });
    }

    // 内部锯齿微扰亮白核心
    let inner_pts = 48usize;
    let mut core: Vec<(f32, f32)> = Vec::with_capacity(inner_pts);
    for i in 0..inner_pts {
        let a = (i as f32 / inner_pts as f32) * 2.0 * PI;
        let r_mod = 0.92 + pseudo_rng(i * 29, seed) * 0.12;
        core.push((cx + rx * r_mod * a.cos(), cy + ry * r_mod * a.sin()));
    }
    let (min_x, min_y, max_x, max_y) = poly_bounds(&core, 2.0);
    paint_sdf(img, min_x, min_y, max_x, max_y, 0.5, fill, fill, false, |px, py| {
        sd_polygon(px, py, &core)
    });
}

/// 4. 日漫柔雾羽化内心独白/思考泡（无硬边，多层有机柔光白雾）
fn render_soft_monologue(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    fill: [u8; 3],
    seed: f32,
) {
    let (w, h) = img.dimensions();
    let max_rx = rx * 1.30;
    let max_ry = ry * 1.30;
    let x0 = (cx - max_rx).floor().max(0.0) as u32;
    let y0 = (cy - max_ry).floor().max(0.0) as u32;
    let x1 = (cx + max_rx).ceil().min(w.saturating_sub(1) as f32) as u32;
    let y1 = (cy + max_ry).ceil().min(h.saturating_sub(1) as f32) as u32;

    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = (x as f32 + 0.5 - cx) / rx.max(1.0);
            let dy = (y as f32 + 0.5 - cy) / ry.max(1.0);
            let a = dy.atan2(dx);
            let wobble = 1.0 + 0.035 * (a * 5.0 + seed).sin() + 0.025 * (a * 9.0 - seed).cos();
            let norm_r = dx.hypot(dy) / wobble;
            if norm_r >= 1.26 {
                continue;
            }
            // 平滑高斯式羽化透明度：核心 0.96，边缘柔和渐变至 0
            let alpha = if norm_r <= 0.82 {
                0.96
            } else {
                let t = ((1.26 - norm_r) / 0.44).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t) * 0.96
            };
            blend_rgba(img.get_pixel_mut(x, y), fill, alpha);
        }
    }
}

/// 6. 旁白方框
#[allow(clippy::too_many_arguments)]
fn render_narration_box(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    border_px: f32,
    fill: [u8; 3],
    border: [u8; 3],
) {
    let corner = 3.0f32;
    paint_sdf(
        img,
        (cx - rx - border_px - 3.0) as i32,
        (cy - ry - border_px - 3.0) as i32,
        (cx + rx + border_px + 3.0) as i32,
        (cy + ry + border_px + 3.0) as i32,
        border_px,
        fill,
        border,
        true,
        |px, py| {
            let qx = (px - cx).abs() - (rx - corner).max(1.0);
            let qy = (py - cy).abs() - (ry - corner).max(1.0);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner
        },
    );
}

/// 在原图副本上叠加 `0.1 ~ 0.9` 归一化坐标网格与刻度数字，供 Agent 精准定位气泡中心和尾巴落点。
pub fn draw_coord_grid(img: &DynamicImage) -> RgbaImage {
    let mut canvas = img.to_rgba8();
    let (w, h) = canvas.dimensions();
    let line_color = [220u8, 45, 45];
    let badge_bg = Rgba([20, 20, 20, 200]);
    let white = Rgba([255, 255, 255, 255]);

    for step in 1..10u32 {
        let gx = (w * step) / 10;
        let gy = (h * step) / 10;
        for y in 0..h {
            if gx < w {
                blend_rgba(canvas.get_pixel_mut(gx, y), line_color, 0.35);
            }
        }
        for x in 0..w {
            if gy < h {
                blend_rgba(canvas.get_pixel_mut(x, gy), line_color, 0.35);
            }
        }
        let label = format!("0.{step}");
        draw_small_badge(&mut canvas, &label, gx.saturating_sub(14), 4, badge_bg, white);
        draw_small_badge(&mut canvas, &label, 4, gy.saturating_sub(9), badge_bg, white);
    }
    canvas
}

fn draw_small_badge(
    canvas: &mut RgbaImage,
    text: &str,
    x: u32,
    y: u32,
    bg: Rgba<u8>,
    fg: Rgba<u8>,
) {
    let (w, h) = canvas.dimensions();
    let scale = 2u32;
    let bw = (text.len() as u32) * (6 * scale) + 6;
    let bh = 7 * scale + 6;
    let bx = x.min(w.saturating_sub(bw));
    let by = y.min(h.saturating_sub(bh));
    for py in by..(by + bh).min(h) {
        for px in bx..(bx + bw).min(w) {
            blend_rgba(canvas.get_pixel_mut(px, py), [bg[0], bg[1], bg[2]], 0.72);
        }
    }
    let mut cx = bx + 3;
    for ch in text.chars() {
        let glyph = match ch {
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
            '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
            _ => [0; 7],
        };
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if (bits >> (4 - col)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + col * scale + sx;
                            let py = by + 3 + (row_idx as u32) * scale + sy;
                            if px < w && py < h {
                                canvas.put_pixel(px, py, fg);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn draw_all_five_manga_bubble_styles_cleanly() {
        let Ok(font) = super::super::typesetter::load_font(Path::new(".")) else {
            return;
        };
        let mut img = RgbaImage::from_pixel(640, 800, Rgba([110, 125, 145, 255]));
        for (style, cx, cy, text) in [
            (BubbleStyle::Speech, 0.25, 0.18, "别过来！"),
            (BubbleStyle::Shout, 0.72, 0.20, "给我站住！"),
            (BubbleStyle::Flash, 0.28, 0.50, "不可能！！"),
            (BubbleStyle::Monologue, 0.28, 0.80, "那一刻空气凝固了。"),
            (BubbleStyle::Narration, 0.72, 0.82, "次日清晨。"),
        ] {
            let info = draw_bubble_and_typeset(
                &mut img,
                &font,
                &DrawBubbleSpec {
                    cx,
                    cy,
                    width: None,
                    height: None,
                    tail: Some((0.5, 0.5)),
                    style,
                    text: text.into(),
                    direction: TextDirection::Horizontal,
                    fill_color: [255, 255, 255],
                    border_color: [20, 20, 20],
                    text_color: None,
                    font_size: None,
                    stroke: false,
                    exact_size: false,
                },
            );
            assert!(info.font_size >= 12.0, "style {:?} font size too small", style);
        }
        assert_eq!(*img.get_pixel(2, 2), Rgba([110, 125, 145, 255]));
    }

    #[test]
    fn bubble_shrinks_to_text_and_clamps_tiny_font_size() {
        let Ok(font) = super::super::typesetter::load_font(Path::new(".")) else {
            return;
        };
        let mut img = RgbaImage::from_pixel(832, 1216, Rgba([40, 40, 48, 255]));
        // 模拟模型传入超大 width/height 与过小 font_size
        let info = draw_bubble_and_typeset(
            &mut img,
            &font,
            &DrawBubbleSpec {
                cx: 0.5,
                cy: 0.5,
                width: Some(0.55),
                height: Some(0.40),
                tail: None,
                style: BubbleStyle::Speech,
                text: "正是六阶龙血种马王！\n刚灌了十倍催情软筋散！".into(),
                direction: TextDirection::Horizontal,
                fill_color: [255, 255, 255],
                border_color: [20, 20, 20],
                text_color: None,
                font_size: Some(12.0),
                stroke: false,
                exact_size: false,
            },
        );
        // 字号被护栏保护到 >= 20px（不会变成 12px 蚂蚁字）
        assert!(
            info.font_size >= 20.0,
            "expected readable font size >= 20, got {}",
            info.font_size
        );
        // 气泡高度自动紧贴两行文字收缩，不会拉成 0.40 * 1216 ≈ 486px 的巨大空椭圆
        let drawn_h = info.bbox[3].saturating_sub(info.bbox[1]);
        assert!(
            drawn_h < 220,
            "expected bubble height to shrink snugly around 2 lines, got {drawn_h}px"
        );
    }

    #[test]
    fn export_bubble_preview_when_requested() {
        let Ok(font) = super::super::typesetter::load_font(Path::new(".")) else {
            return;
        };
        if let Ok(out_dir) = std::env::var("WB_EXPORT_BUBBLE_PREVIEW_DIR") {
            let out_path = Path::new(&out_dir);
            let _ = std::fs::create_dir_all(out_path);
            let make_bg = |w: u32, h: u32| -> RgbaImage {
                let mut bg = RgbaImage::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        let fx = x as f32 / w as f32;
                        let fy = y as f32 / h as f32;
                        let wave = ((fx * 7.0 + fy * 4.0).sin() * 0.5 + 0.5) * 14.0
                            + ((fx * 17.0 - fy * 13.0).cos() * 0.5 + 0.5) * 8.0;
                        let r = (26.0 + fx * 14.0 + wave) as u8;
                        let g = (34.0 + fy * 16.0 + wave) as u8;
                        let b = (40.0 + (1.0 - fx) * 18.0 + wave) as u8;
                        bg.put_pixel(x, y, Rgba([r, g, b, 255]));
                    }
                }
                bg
            };
            let samples: &[(&str, BubbleStyle, &str, TextDirection, [u8; 3], [u8; 3], Option<[u8; 3]>, Option<(f32, f32)>)] = &[
                ("speech_ref_manga", BubbleStyle::Speech, "居然在这种地方\n被他摆布成这样…\n真是太可笑了…\n完全停不下来呀…", TextDirection::Vertical, [255, 255, 255], [16, 16, 18], Some([20, 20, 22]), Some((0.06, 0.54))),
                ("speech", BubbleStyle::Speech, "哈啊…灵力\n提不起来了…", TextDirection::Vertical, [252, 253, 255], [70, 155, 225], Some([18, 18, 22]), Some((0.86, 0.78))),
                ("speech_dark", BubbleStyle::Speech, "桀桀…好香的\n人类女人味…", TextDirection::Vertical, [30, 58, 22], [78, 142, 34], Some([248, 250, 245]), Some((0.88, 0.52))),
                ("shout", BubbleStyle::Shout, "搜！她中了蚀\n灵散\n逃不远的！", TextDirection::Vertical, [42, 32, 26], [195, 110, 42], Some([248, 246, 242]), None),
                ("flash", BubbleStyle::Flash, "不可能！！\n怎么会？！", TextDirection::Vertical, [255, 255, 255], [20, 20, 22], Some([18, 18, 20]), None),
                ("monologue", BubbleStyle::Monologue, "先在这荒洞撑过\n今夜…绝不能\n落在他们手里…", TextDirection::Vertical, [255, 255, 255], [20, 20, 20], Some([18, 18, 20]), None),
                ("narration", BubbleStyle::Narration, "洞外暴雨倾盆，\n杀机四伏。", TextDirection::Horizontal, [250, 248, 244], [24, 24, 26], Some([18, 18, 20]), None),
            ];
            for (name, style, text, direction, fill_color, border_color, text_color, tail) in samples {
                let mut canvas = make_bg(420, 460);
                draw_bubble_and_typeset(
                    &mut canvas,
                    &font,
                    &DrawBubbleSpec {
                        cx: 0.48,
                        cy: 0.48,
                        width: None,
                        height: None,
                        tail: *tail,
                        style: *style,
                        text: (*text).into(),
                        direction: *direction,
                        fill_color: *fill_color,
                        border_color: *border_color,
                        text_color: *text_color,
                        font_size: None,
                        stroke: false,
                        exact_size: false,
                    },
                );
                let _ = canvas.save(out_path.join(format!("bubble_real_{name}.png")));
            }
        }
    }
}
