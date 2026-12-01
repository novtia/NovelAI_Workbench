//! 中文漫画嵌字排版引擎（基于 `ab_glyph`）。
//!
//! - 支持日漫标准竖排（从右到左列、竖排标点映射）与横排居中排版；
//! - 根据气泡安全内框自动二分查找最佳字号，确保台词饱满且绝不溢框；
//! - 优先加载 `<data_dir>/fonts/` 下的自定义字体，其次自动加载系统自带黑体/微软雅黑。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ab_glyph::{Font, FontArc, FontVec, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};
use serde::Serialize;

use super::cleaner::clean_bubble;
use super::{TextDirection, TypesetSpec};

static FONT_CACHE: OnceLock<Mutex<HashMap<PathBuf, FontArc>>> = OnceLock::new();

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComicFontOption {
    pub id: String,
    pub label: String,
    pub source: String,
    pub path: String,
}

pub fn fonts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("fonts")
}

fn system_font_candidates() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let win_fonts = std::env::var("WINDIR")
            .map(|w| PathBuf::from(w).join("Fonts"))
            .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\Fonts"));
        for (label, name) in [
            ("微软雅黑 粗体（系统）", "msyhbd.ttc"),
            ("微软雅黑 常规（系统）", "msyh.ttc"),
            ("黑体 SimHei（系统）", "simhei.ttf"),
            ("游ゴシック 粗体（系统）", "YuGothB.ttc"),
            ("宋体 SimSun（系统）", "simsun.ttc"),
            ("楷体 KaiTi（系统）", "simkai.ttf"),
        ] {
            out.push((label, win_fonts.join(name)));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for (label, p) in [
            ("苹方 PingFang（系统）", "/System/Library/Fonts/PingFang.ttc"),
            (
                "冬青黑体（系统）",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
            ),
            ("华文黑体（系统）", "/System/Library/Fonts/STHeiti Medium.ttc"),
        ] {
            out.push((label, PathBuf::from(p)));
        }
    }
    #[cfg(target_os = "linux")]
    {
        for (label, p) in [
            (
                "思源黑体 粗体（系统）",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            ),
            (
                "思源黑体 常规（系统）",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            ),
            (
                "文泉驿正黑（系统）",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            ),
        ] {
            out.push((label, PathBuf::from(p)));
        }
    }
    out
}

/// 扫描 `<data_dir>/fonts/` 自定义字体与系统自带中文字体，供设置页下拉选择。
pub fn list_available_fonts(data_dir: &Path) -> Vec<ComicFontOption> {
    let mut out = Vec::new();
    let custom_dir = fonts_dir(data_dir);
    if let Ok(rd) = std::fs::read_dir(&custom_dir) {
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        for p in files {
            let fname = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if fname.is_empty() {
                continue;
            }
            out.push(ComicFontOption {
                id: format!("custom:{fname}"),
                label: format!("{fname}（自定义）"),
                source: "custom".into(),
                path: p.to_string_lossy().into_owned(),
            });
        }
    }
    for (label, path) in system_font_candidates() {
        if path.exists() {
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            out.push(ComicFontOption {
                id: format!("system:{fname}"),
                label: label.to_string(),
                source: "system".into(),
                path: path.to_string_lossy().into_owned(),
            });
        }
    }
    out
}

fn load_font_from_path(path: &Path) -> Option<FontArc> {
    let cache = FONT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(g) = cache.lock() {
        if let Some(f) = g.get(path) {
            return Some(f.clone());
        }
    }
    let bytes = std::fs::read(path).ok()?;
    let font = FontArc::try_from_vec(bytes.clone())
        .ok()
        .or_else(|| FontVec::try_from_vec_and_index(bytes, 0).ok().map(FontArc::new))?;
    if let Ok(mut g) = cache.lock() {
        g.insert(path.to_path_buf(), font.clone());
    }
    Some(font)
}

/// 按设置值（空串=自动，`custom:<filename>` 或 `system:<filename>` 或绝对路径）加载字体。
pub fn load_font_by_choice(data_dir: &Path, preferred: &str) -> Result<FontArc, String> {
    let pref = preferred.trim();
    if !pref.is_empty() {
        if let Some(name) = pref.strip_prefix("custom:") {
            let p = fonts_dir(data_dir).join(name);
            if let Some(f) = load_font_from_path(&p) {
                return Ok(f);
            }
        } else if let Some(name) = pref.strip_prefix("system:") {
            for (_, p) in system_font_candidates() {
                if p.file_name().and_then(|n| n.to_str()) == Some(name) {
                    if let Some(f) = load_font_from_path(&p) {
                        return Ok(f);
                    }
                }
            }
        } else {
            let p = PathBuf::from(pref);
            if let Some(f) = load_font_from_path(&p) {
                return Ok(f);
            }
        }
    }
    load_font(data_dir)
}

/// 加载默认优先级中文字体（优先 `<data_dir>/fonts/`，其次系统自带中文字体）。
pub fn load_font(data_dir: &Path) -> Result<FontArc, String> {
    for opt in list_available_fonts(data_dir) {
        if let Some(f) = load_font_from_path(Path::new(&opt.path)) {
            return Ok(f);
        }
    }
    Err(format!(
        "未找到可用的中文字体，请将 .ttf / .otf / .ttc 中文字体放入 {}",
        fonts_dir(data_dir).display()
    ))
}

/// 执行清洗 + 嵌字（原地修改 `img`），返回实际渲染使用的字号。
pub fn render_typeset_item(
    img: &mut RgbaImage,
    font: &FontArc,
    spec: &TypesetSpec,
) -> f32 {
    let (safe_rect, is_dark) = if spec.clean {
        let cleaned = clean_bubble(img, spec.bbox);
        (cleaned.safe_rect, cleaned.is_dark)
    } else {
        let (_, dark) = super::cleaner::estimate_bubble_bg(img, spec.bbox);
        (inset_box(spec.bbox, 0.08), dark)
    };

    render_typeset_into_rect(img, font, spec, safe_rect, is_dark)
}

/// 直接在指定 `spec.bbox` 内精确居中嵌字（不做二次 `inset_box` 内缩），供矢量气泡引擎精确排版使用。
pub fn render_typeset_exact(
    img: &mut RgbaImage,
    font: &FontArc,
    spec: &TypesetSpec,
) -> f32 {
    let is_dark = if spec.color.is_some() {
        false
    } else {
        super::cleaner::estimate_bubble_bg(img, spec.bbox).1
    };
    render_typeset_into_rect(img, font, spec, spec.bbox, is_dark)
}

fn render_typeset_into_rect(
    img: &mut RgbaImage,
    font: &FontArc,
    spec: &TypesetSpec,
    safe_rect: [u32; 4],
    is_dark: bool,
) -> f32 {
    let text = spec.text.trim();
    if text.is_empty() {
        return 0.0;
    }

    let color = spec.color.unwrap_or_else(|| {
        if is_dark {
            [248, 248, 248]
        } else {
            [18, 18, 18]
        }
    });
    let stroke_color = if (color[0] as u32 + color[1] as u32 + color[2] as u32) < 380 {
        [255, 255, 255]
    } else {
        [16, 16, 16]
    };

    match spec.direction {
        TextDirection::Vertical => render_vertical(
            img,
            font,
            safe_rect,
            text,
            spec.font_size,
            color,
            spec.stroke.then_some(stroke_color),
        ),
        TextDirection::Horizontal => render_horizontal(
            img,
            font,
            safe_rect,
            text,
            spec.font_size,
            color,
            spec.stroke.then_some(stroke_color),
        ),
    }
}

/// 精确测量给定字号与最大约束框下，文字实际排版占据的像素宽高 `(total_w, total_h)`。
/// 与 `render_vertical` / `render_horizontal` 使用完全一致的折行/分列算法。
pub fn measure_typeset_block(
    font: &FontArc,
    raw_text: &str,
    direction: TextDirection,
    font_size: f32,
    max_w: f32,
    max_h: f32,
) -> (f32, f32) {
    match direction {
        TextDirection::Vertical => {
            let clean = collapse_vertical_ellipsis(&sanitize_text_for_font(font, raw_text));
            let text = clean.trim();
            if text.is_empty() {
                return (font_size, font_size);
            }
            let char_step = font_size * 1.04;
            let col_step = font_size * 1.20;
            let max_per_col = ((max_h.max(font_size) / char_step).floor() as usize).max(1);
            let cols = layout_vertical_columns(text, max_per_col);
            if cols.is_empty() {
                return (font_size, font_size);
            }
            let max_col_len = cols.iter().map(Vec::len).max().unwrap_or(1) as f32;
            let total_w = (cols.len() as f32 - 1.0) * col_step + font_size;
            let total_h = (max_col_len - 1.0) * char_step + font_size;
            (total_w, total_h)
        }
        TextDirection::Horizontal => {
            let clean = sanitize_text_for_font(font, raw_text);
            let text = clean.trim();
            if text.is_empty() {
                return (font_size, font_size);
            }
            let lines = layout_horizontal_lines(font, text, font_size, max_w.max(font_size));
            if lines.is_empty() {
                return (font_size, font_size);
            }
            let scaled = font.as_scaled(PxScale::from(font_size));
            let total_w = lines
                .iter()
                .map(|line| {
                    line.chars()
                        .map(|ch| scaled.h_advance(font.glyph_id(ch)).max(font_size * 0.35))
                        .sum::<f32>()
                })
                .fold(font_size, f32::max);
            let line_step = font_size * 1.18;
            let total_h = (lines.len() as f32 - 1.0) * line_step + font_size;
            (total_w, total_h)
        }
    }
}

fn inset_box(r: [u32; 4], ratio: f32) -> [u32; 4] {
    let w = r[2].saturating_sub(r[0]);
    let h = r[3].saturating_sub(r[1]);
    let dx = (w as f32 * ratio).round() as u32;
    let dy = (h as f32 * ratio).round() as u32;
    let nx1 = (r[0] + dx).min(r[2].saturating_sub(4));
    let ny1 = (r[1] + dy).min(r[3].saturating_sub(4));
    let nx2 = r[2].saturating_sub(dx).max(nx1 + 4);
    let ny2 = r[3].saturating_sub(dy).max(ny1 + 4);
    [nx1, ny1, nx2, ny2]
}

fn resolve_renderable_char(font: &FontArc, ch: char) -> Option<char> {
    if ch == '\n' || ch == ' ' {
        return Some(ch);
    }
    if ch.is_control() || matches!(ch, '\u{200B}'..='\u{200F}' | '\u{FE0E}' | '\u{FE0F}' | '\u{FEFF}') {
        return None;
    }
    if font.glyph_id(ch).0 != 0 {
        return Some(ch);
    }
    let fallback = match ch {
        '―' | '─' | '━' => '—',
        '⋯' => '…',
        '～' => '~',
        '♥' | '❤' | '♡' => '♡',
        '‼' => '！',
        '⁉' | '⁈' => '？',
        _ => return None,
    };
    (font.glyph_id(fallback).0 != 0).then_some(fallback)
}

/// 规范化漫画台词中的转义换行符：
/// 把模型常误输出的字面 `\n`、`\r\n`、`/n`、`<br>` 统一转为真正的换行符 `\n`。
pub fn normalize_comic_text(raw: &str) -> String {
    let s = raw
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace("\\r\\n", "\n")
        .replace("\\n", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("<BR/>", "\n")
        .replace("<BR />", "\n")
        .replace("<BR>", "\n")
        .replace("……", "...")
        .replace('…', "...");

    // 兼容模型把换行打成 `/n` 或 `/N`（避免误伤英文路径/单词，仅当后面不是 ASCII 字母时替换）
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '/' && i + 1 < chars.len() && matches!(chars[i + 1], 'n' | 'N') {
            let next_is_ascii_alpha = chars
                .get(i + 2)
                .map(|c| c.is_ascii_alphabetic())
                .unwrap_or(false);
            if !next_is_ascii_alpha {
                out.push('\n');
                i += 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn sanitize_text_for_font(font: &FontArc, raw: &str) -> String {
    normalize_comic_text(raw)
        .chars()
        .filter_map(|ch| resolve_renderable_char(font, ch))
        .collect()
}

fn map_vertical_char(font: &FontArc, ch: char) -> char {
    let mapped = match ch {
        '(' | '（' => '︵',
        ')' | '）' => '︶',
        '「' => '﹁',
        '」' => '﹂',
        '『' => '﹃',
        '』' => '﹄',
        '《' => '︽',
        '》' => '︾',
        '〈' => '︿',
        '〉' => '﹀',
        '【' => '︻',
        '】' => '︼',
        '—' | '─' | '-' => '︱',
        '…' => '⋮',
        '~' | '～' => '∫',
        _ => ch,
    };
    if mapped != ch && font.glyph_id(mapped).0 != 0 {
        mapped
    } else {
        ch
    }
}

fn is_cjk_corner_punct(ch: char) -> bool {
    matches!(ch, '，' | '。' | '、' | ',')
}

/// 竖排专用：将连续英文点（`...` / `..`）折叠为单个竖排三连点占位符 `⋮`，
/// 避免三个点占满 3 个字高或被跨列拆散；6 个点（`......`）折叠为两个连续 `⋮⋮`。
fn collapse_vertical_ellipsis(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '.' {
            let start = i;
            while i < chars.len() && chars[i] == '.' {
                i += 1;
            }
            let count = i - start;
            if count == 1 {
                out.push('.');
            } else {
                let groups = (count + 2) / 3;
                for _ in 0..groups {
                    out.push('⋮');
                }
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// 在竖排列中轴线 `(cx, gy)` 上矢量绘制标准日漫三连圆点（抗锯齿 + 可选反色描边）。
fn draw_vertical_ellipsis(
    img: &mut RgbaImage,
    cx: f32,
    gy: f32,
    font_size: f32,
    color: [u8; 3],
    stroke: Option<[u8; 3]>,
) {
    let r = (font_size * 0.085).clamp(1.6, 5.5);
    let spacing = font_size * 0.28;
    let offsets = [-spacing, 0.0f32, spacing];
    let stroke_extra = (font_size * 0.065).clamp(1.2, 2.8);

    let draw_disc = |canvas: &mut RgbaImage, dx: f32, dy: f32, radius: f32, rgb: [u8; 3]| {
        let w = canvas.width() as i32;
        let h = canvas.height() as i32;
        let min_x = (dx - radius - 1.0).floor() as i32;
        let max_x = (dx + radius + 1.0).ceil() as i32;
        let min_y = (dy - radius - 1.0).floor() as i32;
        let max_y = (dy + radius + 1.0).ceil() as i32;
        for py in min_y.max(0)..=max_y.min(h - 1) {
            for px in min_x.max(0)..=max_x.min(w - 1) {
                let dist = ((px as f32 + 0.5) - dx).hypot((py as f32 + 0.5) - dy);
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                if cov <= 0.001 {
                    continue;
                }
                let p = canvas.get_pixel_mut(px as u32, py as u32);
                let inv = 1.0 - cov;
                p.0[0] = (rgb[0] as f32 * cov + p.0[0] as f32 * inv).round() as u8;
                p.0[1] = (rgb[1] as f32 * cov + p.0[1] as f32 * inv).round() as u8;
                p.0[2] = (rgb[2] as f32 * cov + p.0[2] as f32 * inv).round() as u8;
                p.0[3] = 255;
            }
        }
    };

    if let Some(sc) = stroke {
        for off in offsets {
            draw_disc(img, cx, gy + off, r + stroke_extra, sc);
        }
    }
    for off in offsets {
        draw_disc(img, cx, gy + off, r, color);
    }
}

fn layout_vertical_columns(text: &str, max_chars_per_col: usize) -> Vec<Vec<char>> {
    let cap = max_chars_per_col.max(1);
    let mut cols: Vec<Vec<char>> = Vec::new();
    for para in text.split('\n') {
        let chars: Vec<char> = para.chars().filter(|c| *c != '\r').collect();
        if chars.is_empty() {
            continue;
        }
        let mut cur: Vec<char> = Vec::new();
        for ch in chars {
            // 避免标点或省略号孤零零落在下一列开头
            if cur.len() >= cap
                && !matches!(
                    ch,
                    '，' | '。' | '！' | '？' | '、' | '」' | '』' | '）' | '!' | '?' | '.' | '⋮'
                )
            {
                cols.push(std::mem::take(&mut cur));
            }
            cur.push(ch);
        }
        if !cur.is_empty() {
            cols.push(cur);
        }
    }
    cols
}

fn vertical_fits(text: &str, font_size: f32, box_w: f32, box_h: f32) -> bool {
    let char_step = font_size * 1.04;
    let col_step = font_size * 1.20;
    let max_per_col = ((box_h / char_step).floor() as usize).max(1);
    let cols = layout_vertical_columns(text, max_per_col);
    if cols.is_empty() {
        return true;
    }
    let max_col_len = cols.iter().map(Vec::len).max().unwrap_or(1) as f32;
    let total_w = (cols.len() as f32 - 1.0) * col_step + font_size;
    let total_h = (max_col_len - 1.0) * char_step + font_size;
    total_w <= box_w && total_h <= box_h
}

fn render_vertical(
    img: &mut RgbaImage,
    font: &FontArc,
    rect: [u32; 4],
    raw_text: &str,
    fixed_size: Option<f32>,
    color: [u8; 3],
    stroke: Option<[u8; 3]>,
) -> f32 {
    let clean_text = collapse_vertical_ellipsis(&sanitize_text_for_font(font, raw_text));
    let text = clean_text.trim();
    if text.is_empty() {
        return 0.0;
    }
    let box_w = rect[2].saturating_sub(rect[0]).max(8) as f32;
    let box_h = rect[3].saturating_sub(rect[1]).max(8) as f32;

    let font_size = fixed_size.unwrap_or_else(|| {
        let mut lo = 13.0f32;
        let mut hi = (box_w.min(box_h) * 0.85).clamp(18.0, 64.0);
        for _ in 0..14 {
            let mid = (lo + hi) * 0.5;
            if vertical_fits(text, mid, box_w, box_h) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo.floor().max(12.0)
    });

    let char_step = font_size * 1.04;
    let col_step = font_size * 1.20;
    let max_per_col = ((box_h / char_step).floor() as usize).max(1);
    let cols = layout_vertical_columns(text, max_per_col);
    if cols.is_empty() {
        return font_size;
    }

    let total_w = (cols.len() as f32 - 1.0) * col_step + font_size;
    let max_col_len = cols.iter().map(Vec::len).max().unwrap_or(1) as f32;
    let total_h = (max_col_len - 1.0) * char_step + font_size;

    let start_right_x = rect[0] as f32 + (box_w + total_w) * 0.5 - font_size * 0.5;
    let start_top_y = rect[1] as f32 + (box_h - total_h) * 0.5;

    let scale = PxScale::from(font_size);
    for (col_idx, col) in cols.iter().enumerate() {
        let cx = start_right_x - (col_idx as f32) * col_step;
        for (row_idx, &orig_ch) in col.iter().enumerate() {
            if orig_ch.is_whitespace() {
                continue;
            }
            if orig_ch == '⋮' {
                let gy = start_top_y + (row_idx as f32) * char_step + font_size * 0.5;
                draw_vertical_ellipsis(img, cx, gy, font_size, color, stroke);
                continue;
            }
            let ch = map_vertical_char(font, orig_ch);
            let mut gx = cx;
            let mut gy = start_top_y + (row_idx as f32) * char_step + font_size * 0.5;
            if is_cjk_corner_punct(orig_ch) {
                gx += font_size * 0.20;
                gy -= font_size * 0.20;
            }
            draw_glyph_centered(img, font, scale, ch, gx, gy, color, stroke);
        }
    }
    font_size
}

fn layout_horizontal_lines(font: &FontArc, text: &str, font_size: f32, max_w: f32) -> Vec<String> {
    let scaled = font.as_scaled(PxScale::from(font_size));
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let trimmed = para.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0.0f32;
        for ch in trimmed.chars() {
            let adv = scaled.h_advance(font.glyph_id(ch)).max(font_size * 0.35);
            if !cur.is_empty() && cur_w + adv > max_w {
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            }
            cur.push(ch);
            cur_w += adv;
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    lines
}

fn horizontal_fits(font: &FontArc, text: &str, font_size: f32, box_w: f32, box_h: f32) -> bool {
    let lines = layout_horizontal_lines(font, text, font_size, box_w);
    if lines.is_empty() {
        return true;
    }
    let line_step = font_size * 1.18;
    let total_h = (lines.len() as f32 - 1.0) * line_step + font_size;
    total_h <= box_h
}

fn render_horizontal(
    img: &mut RgbaImage,
    font: &FontArc,
    rect: [u32; 4],
    raw_text: &str,
    fixed_size: Option<f32>,
    color: [u8; 3],
    stroke: Option<[u8; 3]>,
) -> f32 {
    let clean_text = sanitize_text_for_font(font, raw_text);
    let text = clean_text.trim();
    if text.is_empty() {
        return 0.0;
    }
    let box_w = rect[2].saturating_sub(rect[0]).max(8) as f32;
    let box_h = rect[3].saturating_sub(rect[1]).max(8) as f32;

    let font_size = fixed_size.unwrap_or_else(|| {
        let mut lo = 13.0f32;
        let mut hi = (box_w.min(box_h) * 0.85).clamp(18.0, 64.0);
        for _ in 0..14 {
            let mid = (lo + hi) * 0.5;
            if horizontal_fits(font, text, mid, box_w, box_h) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo.floor().max(12.0)
    });

    let lines = layout_horizontal_lines(font, text, font_size, box_w);
    if lines.is_empty() {
        return font_size;
    }

    let scale = PxScale::from(font_size);
    let scaled = font.as_scaled(scale);
    let line_step = font_size * 1.18;
    let total_h = (lines.len() as f32 - 1.0) * line_step + font_size;
    let start_y = rect[1] as f32 + (box_h - total_h) * 0.5;

    for (line_idx, line) in lines.iter().enumerate() {
        let line_w: f32 = line
            .chars()
            .map(|ch| scaled.h_advance(font.glyph_id(ch)).max(font_size * 0.35))
            .sum();
        let mut x = rect[0] as f32 + (box_w - line_w) * 0.5;
        let cy = start_y + (line_idx as f32) * line_step + font_size * 0.5;
        for ch in line.chars() {
            let adv = scaled.h_advance(font.glyph_id(ch)).max(font_size * 0.35);
            if !ch.is_whitespace() {
                draw_glyph_centered(img, font, scale, ch, x + adv * 0.5, cy, color, stroke);
            }
            x += adv;
        }
    }
    font_size
}

fn draw_glyph_centered(
    img: &mut RgbaImage,
    font: &FontArc,
    scale: PxScale,
    ch: char,
    cx: f32,
    cy: f32,
    color: [u8; 3],
    stroke: Option<[u8; 3]>,
) {
    let gid = font.glyph_id(ch);
    if gid.0 == 0 {
        return;
    }
    let glyph = gid.with_scale(scale);
    let Some(outlined) = font.outline_glyph(glyph) else {
        return;
    };
    let bounds = outlined.px_bounds();
    let gw = bounds.width();
    let gh = bounds.height();
    let base_x = (cx - gw * 0.5).round() as i32;
    let base_y = (cy - gh * 0.5).round() as i32;

    if let Some(sc) = stroke {
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
            raster_blend(img, &outlined, base_x + dx, base_y + dy, sc);
        }
    }
    raster_blend(img, &outlined, base_x, base_y, color);
}

fn raster_blend(
    img: &mut RgbaImage,
    outlined: &ab_glyph::OutlinedGlyph,
    base_x: i32,
    base_y: i32,
    color: [u8; 3],
) {
    let (w, h) = img.dimensions();
    outlined.draw(|gx, gy, cov| {
        let alpha = cov.clamp(0.0, 1.0);
        if alpha <= 0.01 {
            return;
        }
        let px = base_x + gx as i32;
        let py = base_y + gy as i32;
        if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
            return;
        }
        let dst = img.get_pixel_mut(px as u32, py as u32);
        let inv = 1.0 - alpha;
        *dst = Rgba([
            (dst[0] as f32 * inv + color[0] as f32 * alpha).round().clamp(0.0, 255.0) as u8,
            (dst[1] as f32 * inv + color[1] as f32 * alpha).round().clamp(0.0, 255.0) as u8,
            (dst[2] as f32 * inv + color[2] as f32 * alpha).round().clamp(0.0, 255.0) as u8,
            255,
        ]);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_comic_text_handles_escaped_newlines() {
        assert_eq!(normalize_comic_text("洞外那帮人\\n还没走"), "洞外那帮人\n还没走");
        assert_eq!(normalize_comic_text("别乱叫/n快闭嘴"), "别乱叫\n快闭嘴");
        assert_eq!(normalize_comic_text("第一行\\r\\n第二行<br/>第三行"), "第一行\n第二行\n第三行");
        assert_eq!(normalize_comic_text("a/name"), "a/name");
    }

    #[test]
    fn vertical_column_layout_wraps_cleanly() {
        let cols = layout_vertical_columns("你好世界！\n测试一下", 4);
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0].iter().collect::<String>(), "你好世界！");
        assert_eq!(cols[1].iter().collect::<String>(), "测试一下");
    }

    #[test]
    fn typeset_renders_chinese_into_bubble_on_windows() {
        let Ok(font) = load_font(Path::new(".")) else {
            return;
        };
        let mut img = RgbaImage::from_pixel(160, 220, Rgba([255, 255, 255, 255]));
        let spec = TypesetSpec {
            bbox: [10, 10, 150, 210],
            text: "笨蛋，别看这边啦！".into(),
            direction: TextDirection::Vertical,
            clean: false,
            font_size: None,
            color: Some([15, 15, 15]),
            stroke: false,
        };
        let used = render_typeset_item(&mut img, &font, &spec);
        assert!(used >= 12.0);
        // 确认确实渲染出了深色字形像素
        let dark_pixels = img.pixels().filter(|p| p[0] < 100 && p[1] < 100 && p[2] < 100).count();
        assert!(dark_pixels > 50, "expected rendered Chinese glyph pixels, got {dark_pixels}");
    }
}
