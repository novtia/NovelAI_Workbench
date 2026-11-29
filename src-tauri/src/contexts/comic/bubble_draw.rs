//! 手绘日漫级矢量抗锯齿漫画气泡绘制引擎（纯 Rust 渲染）与归一化坐标网格辅助图。
//!
//! 支持 6 种漫画气泡样式：
//! - `speech`：微有机手绘超椭圆对话气泡 + 平滑弯曲尖尾 + 柔和投影
//! - `shout`：日漫内凹弧线锋利爆炸气泡（22 个宽窄长短错落尖刺 + 向内深凹贝塞尔弧线）
//! - `flash`：日漫海胆闪光集中线喊叫泡（`ウニフラッシュ`，56 根放射针刺 + 亮白核心）
//! - `thought`：非对称 16 瓣手绘蓬松云 + 弯曲渐变小圆泡链
//! - `monologue`：日漫柔雾羽化内心独白泡（无硬边多层有机羽化白雾）
//! - `narration`：微圆角黑边旁白方框 + 柔和投影

use std::f32::consts::PI;

use ab_glyph::FontArc;
use image::{DynamicImage, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use super::typesetter::render_typeset_item;
use super::{TextDirection, TypesetSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleStyle {
    Speech,
    Shout,
    Flash,
    Thought,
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

/// 根据台词字数、排版方向与图幅，自动估算紧凑饱满的气泡像素宽高 `(w, h)`。
fn auto_bubble_size(
    text: &str,
    direction: TextDirection,
    style: BubbleStyle,
    img_w: u32,
    img_h: u32,
) -> (f32, f32) {
    let chars: usize = text.chars().filter(|c| !c.is_whitespace()).count().max(1);
    let base_unit = (img_w.min(img_h) as f32 * 0.028).clamp(18.0, 34.0);

    let (mut bw, mut bh) = match direction {
        TextDirection::Vertical => {
            let per_col = if chars <= 5 {
                chars.max(3)
            } else if chars <= 12 {
                6
            } else {
                8
            };
            let cols = (chars + per_col - 1) / per_col;
            let w = (cols as f32 * 1.32 + 1.5) * base_unit;
            let h = (per_col as f32 * 1.10 + 1.6) * base_unit;
            (w.max(h * 0.48), h)
        }
        TextDirection::Horizontal => {
            let per_line = if chars <= 6 {
                chars.max(4)
            } else if chars <= 14 {
                7
            } else {
                9
            };
            let lines = (chars + per_line - 1) / per_line;
            let w = (per_line as f32 * 1.12 + 1.7) * base_unit;
            let h = (lines as f32 * 1.32 + 1.45) * base_unit;
            (w, h.max(w * 0.42))
        }
    };

    if matches!(
        style,
        BubbleStyle::Shout | BubbleStyle::Flash | BubbleStyle::Thought
    ) {
        bw *= 1.10;
        bh *= 1.10;
    }

    let max_w = img_w as f32 * 0.42;
    let max_h = img_h as f32 * 0.40;
    let min_w = (img_w as f32 * 0.10).max(84.0);
    let min_h = (img_h as f32 * 0.085).max(76.0);
    (bw.clamp(min_w, max_w), bh.clamp(min_h, max_h))
}

/// 在图片上绘制单个漫画气泡并嵌入中文台词，返回实际绘制边界框与字号。
pub fn draw_bubble_and_typeset(
    img: &mut RgbaImage,
    font: &FontArc,
    spec: &DrawBubbleSpec,
) -> DrawnBubbleInfo {
    let (img_w, img_h) = img.dimensions();
    let (auto_w, auto_h) =
        auto_bubble_size(&spec.text, spec.direction, spec.style, img_w, img_h);
    let mut bw = spec
        .width
        .map(|w| w.clamp(0.06, 0.80) * img_w as f32)
        .unwrap_or(auto_w);
    let mut bh = spec
        .height
        .map(|h| h.clamp(0.06, 0.80) * img_h as f32)
        .unwrap_or(auto_h);

    if spec.style != BubbleStyle::Narration {
        if bw > bh * 3.1 {
            bh = (bw / 3.1).min(img_h as f32 * 0.42);
        } else if bh > bw * 2.8 {
            bw = (bh / 2.8).min(img_w as f32 * 0.42);
        }
    }

    let rx = bw * 0.5;
    let ry = bh * 0.5;
    let cx = (spec.cx.clamp(0.04, 0.96) * img_w as f32)
        .clamp(rx + 8.0, (img_w as f32 - rx - 8.0).max(rx));
    let cy = (spec.cy.clamp(0.04, 0.96) * img_h as f32)
        .clamp(ry + 8.0, (img_h as f32 - ry - 8.0).max(ry));

    let border_px = (img_w.min(img_h) as f32 * 0.0028).clamp(2.0, 3.2);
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
        BubbleStyle::Thought => {
            render_fluffy_thought(
                img,
                cx,
                cy,
                rx,
                ry,
                tail_px,
                border_px * 0.88,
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

    let (pad_x, pad_y) = match spec.style {
        BubbleStyle::Narration => (0.08, 0.10),
        BubbleStyle::Speech | BubbleStyle::Monologue => (0.11, 0.12),
        BubbleStyle::Thought => (0.15, 0.16),
        BubbleStyle::Shout | BubbleStyle::Flash => (0.15, 0.16),
    };
    let x1 = (cx - rx).round().clamp(0.0, img_w.saturating_sub(1) as f32) as u32;
    let y1 = (cy - ry).round().clamp(0.0, img_h.saturating_sub(1) as f32) as u32;
    let x2 = (cx + rx).round().clamp(0.0, img_w as f32) as u32;
    let y2 = (cy + ry).round().clamp(0.0, img_h as f32) as u32;

    let ix = (bw * pad_x).round() as u32;
    let iy = (bh * pad_y).round() as u32;
    let text_bbox = [
        (x1 + ix).min(x2.saturating_sub(8)),
        (y1 + iy).min(y2.saturating_sub(8)),
        x2.saturating_sub(ix).max(x1 + 8),
        y2.saturating_sub(iy).max(y1 + 8),
    ];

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
        font_size: spec.font_size,
        color: Some(text_color),
        stroke: spec.stroke,
    };
    let used_size = render_typeset_item(img, font, &ts);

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

fn sample_cubic_bezier(
    out: &mut Vec<(f32, f32)>,
    p0: (f32, f32),
    c1: (f32, f32),
    c2: (f32, f32),
    p1: (f32, f32),
    segs: usize,
) {
    for k in 1..=segs {
        let t = k as f32 / segs as f32;
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        out.push((
            u2 * u * p0.0 + 3.0 * u2 * t * c1.0 + 3.0 * u * t2 * c2.0 + t2 * t * p1.0,
            u2 * u * p0.1 + 3.0 * u2 * t * c1.1 + 3.0 * u * t2 * c2.1 + t2 * t * p1.1,
        ));
    }
}

/// 1. 手绘超椭圆对话气泡 + 平滑弯曲尖尾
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
    let pt_on_squircle = |a: f32| -> (f32, f32) {
        let ca = a.cos();
        let sa = a.sin();
        let p = 2.35f32;
        let r = (ca.abs().powf(p) + sa.abs().powf(p)).powf(-1.0 / p);
        let wobble = 1.0 + 0.012 * (a * 3.0 + seed).sin() + 0.008 * (a * 5.0 - seed).cos();
        (cx + rx * r * wobble * ca, cy + ry * r * wobble * sa)
    };

    let tail_ang = tail.and_then(|(tx, ty)| {
        let dist = (tx - cx).hypot(ty - cy);
        if dist < rx.min(ry) * 0.78 {
            None
        } else {
            Some(((ty - cy) / ry.max(1.0)).atan2((tx - cx) / rx.max(1.0)))
        }
    });
    let tail_half_span = 0.20f32;
    let steps = 96usize;
    let mut poly: Vec<(f32, f32)> = Vec::with_capacity(steps + 24);
    let mut tail_inserted = false;

    for i in 0..steps {
        let a = -PI + (i as f32 / steps as f32) * 2.0 * PI;
        if let (Some(ta), Some((tx, ty))) = (tail_ang, tail) {
            let mut diff = a - ta;
            while diff > PI {
                diff -= 2.0 * PI;
            }
            while diff < -PI {
                diff += 2.0 * PI;
            }
            if diff.abs() < tail_half_span {
                if !tail_inserted {
                    tail_inserted = true;
                    let p1 = pt_on_squircle(ta - tail_half_span);
                    let p2 = pt_on_squircle(ta + tail_half_span);
                    let mid = ((p1.0 + p2.0) * 0.5, (p1.1 + p2.1) * 0.5);
                    let vx = tx - mid.0;
                    let vy = ty - mid.1;
                    let dist = vx.hypot(vy).max(1.0);
                    let max_len = (rx.max(ry) * 0.65).clamp(38.0, 74.0);
                    let len = dist.min(max_len);
                    let tip = (mid.0 + vx / dist * len, mid.1 + vy / dist * len);
                    let perp = (-vy / dist, vx / dist);
                    let bend = len * 0.16;
                    poly.push(p1);
                    let c1 = (
                        (p1.0 + tip.0) * 0.5 + perp.0 * bend,
                        (p1.1 + tip.1) * 0.5 + perp.1 * bend,
                    );
                    let c2 = (
                        (p2.0 + tip.0) * 0.5 + perp.0 * bend * 0.6,
                        (p2.1 + tip.1) * 0.5 + perp.1 * bend * 0.6,
                    );
                    sample_quad_bezier(&mut poly, p1, c1, tip, 8);
                    sample_quad_bezier(&mut poly, tip, c2, p2, 8);
                }
                continue;
            }
        }
        poly.push(pt_on_squircle(a));
    }

    let (min_x, min_y, max_x, max_y) = poly_bounds(&poly, border_px + 4.0);
    paint_sdf(img, min_x, min_y, max_x, max_y, border_px, fill, border, true, |px, py| {
        sd_polygon(px, py, &poly)
    });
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

/// 4. 非对称 16 瓣手绘蓬松云思考泡 + 弯曲渐变小圆泡链
#[allow(clippy::too_many_arguments)]
fn render_fluffy_thought(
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
    let count = 16usize;
    let mut weights = Vec::with_capacity(count);
    let mut sum = 0.0f32;
    for i in 0..count {
        let w = 0.55 + pseudo_rng(i * 31 + 2, seed) * 0.95;
        weights.push(w);
        sum += w;
    }
    let mut angles = Vec::with_capacity(count);
    let mut acc = 0.0f32;
    for w in weights {
        angles.push((acc / sum) * 2.0 * PI);
        acc += w;
    }

    let valleys: Vec<(f32, f32)> = angles
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            let inward = 0.87 + pseudo_rng(i * 37, seed) * 0.08;
            (cx + rx * inward * a.cos(), cy + ry * inward * a.sin())
        })
        .collect();

    let mut poly: Vec<(f32, f32)> = Vec::with_capacity(count * 8);
    for i in 0..count {
        let v0 = valleys[i];
        let v1 = valleys[(i + 1) % count];
        let chord = (v1.0 - v0.0).hypot(v1.1 - v0.1);
        let mx = (v0.0 + v1.0) * 0.5;
        let my = (v0.1 + v1.1) * 0.5;
        let ox = mx - cx;
        let oy = my - cy;
        let ol = ox.hypot(oy).max(1.0);
        let ux = ox / ol;
        let uy = oy / ol;
        let puff = chord * (0.46 + pseudo_rng(i * 41, seed) * 0.22);
        let c1 = (v0.0 + (v1.0 - v0.0) * 0.2 + ux * puff, v0.1 + (v1.1 - v0.1) * 0.2 + uy * puff);
        let c2 = (v0.0 + (v1.0 - v0.0) * 0.8 + ux * puff, v0.1 + (v1.1 - v0.1) * 0.8 + uy * puff);
        sample_cubic_bezier(&mut poly, v0, c1, c2, v1, 7);
    }

    let (min_x, min_y, max_x, max_y) = poly_bounds(&poly, border_px + 4.0);
    paint_sdf(img, min_x, min_y, max_x, max_y, border_px, fill, border, true, |px, py| {
        sd_polygon(px, py, &poly)
    });

    if let Some((tx, ty)) = tail {
        let vx = tx - cx;
        let vy = ty - cy;
        let dist = vx.hypot(vy);
        if dist > rx.min(ry) * 0.9 {
            let ux = vx / dist;
            let uy = vy / dist;
            let px = -uy;
            let py = ux;
            let start = (rx * ux).hypot(ry * uy) + 12.0;
            let span = (dist - start).clamp(28.0, 76.0);
            for (t, r_ratio, bend) in [(0.18f32, 0.11f32, 6.0f32), (0.54, 0.075, 9.0), (0.90, 0.048, 5.0)] {
                let bx = cx + ux * (start + span * t) + px * bend;
                let by = cy + uy * (start + span * t) + py * bend;
                let r = (rx.min(ry) * r_ratio).clamp(4.0, 11.5);
                paint_sdf(
                    img,
                    (bx - r - border_px - 2.0) as i32,
                    (by - r - border_px - 2.0) as i32,
                    (bx + r + border_px + 2.0) as i32,
                    (by + r + border_px + 2.0) as i32,
                    border_px * 0.85,
                    fill,
                    border,
                    true,
                    |qx, qy| (qx - bx).hypot(qy - by) - r,
                );
            }
        }
    }
}

/// 5. 日漫柔雾羽化内心独白泡（无硬边，多层有机柔光白雾）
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
    fn draw_all_six_manga_bubble_styles_cleanly() {
        let Ok(font) = super::super::typesetter::load_font(Path::new(".")) else {
            return;
        };
        let mut img = RgbaImage::from_pixel(640, 800, Rgba([110, 125, 145, 255]));
        for (style, cx, cy, text) in [
            (BubbleStyle::Speech, 0.25, 0.18, "别过来！"),
            (BubbleStyle::Shout, 0.72, 0.20, "给我站住！"),
            (BubbleStyle::Flash, 0.28, 0.50, "不可能！！"),
            (BubbleStyle::Thought, 0.72, 0.52, "糟了……"),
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
                },
            );
            assert!(info.font_size >= 12.0, "style {:?} font size too small", style);
        }
        assert_eq!(*img.get_pixel(2, 2), Rgba([110, 125, 145, 255]));
    }
}
