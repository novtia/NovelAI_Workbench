//! 智能气泡洗白模块：保留漫画气泡黑边与外部背景，把内部乱码文字干净洗成气泡底色。
//!
//! 原理：
//! 1. 在气泡框内部采样背景主色（通常为纯白，也自动兼容黑底反转气泡或淡色气泡）；
//! 2. 将接近背景色的像素视为「气泡腔体」，从外部边界做一次洪泛排除气泡外区域，
//!    然后对气泡腔体做孔洞填充（把内部所有深色乱码笔画全部吞并）并微缩 2px 保护边框；
//! 3. 返回洗白后的底色与精确安全排版内框（供嵌字引擎计算最大字号）。

use std::collections::VecDeque;

use image::{Rgba, RgbaImage};

#[derive(Debug, Clone)]
pub struct CleanedBubble {
    /// 检测到的气泡底色 `[r, g, b]`。
    pub bg_color: [u8; 3],
    /// 是否为深色反转气泡（如黑底白字）。
    pub is_dark: bool,
    /// 洗白后的安全嵌字区域 `[x1, y1, x2, y2]`（原图坐标）。
    pub safe_rect: [u32; 4],
}

fn color_dist(a: [u8; 3], b: [u8; 3]) -> u32 {
    let dr = a[0].abs_diff(b[0]) as u32;
    let dg = a[1].abs_diff(b[1]) as u32;
    let db = a[2].abs_diff(b[2]) as u32;
    dr + dg + db
}

fn luma(rgb: [u8; 3]) -> u32 {
    (rgb[0] as u32 * 299 + rgb[1] as u32 * 587 + rgb[2] as u32 * 114) / 1000
}

/// 在气泡内部（避开边缘 15%）统计最常见的量化颜色作为气泡底色。
pub fn estimate_bubble_bg(img: &RgbaImage, bbox: [u32; 4]) -> ([u8; 3], bool) {
    let (w, h) = img.dimensions();
    let x1 = bbox[0].min(w);
    let y1 = bbox[1].min(h);
    let x2 = bbox[2].min(w);
    let y2 = bbox[3].min(h);
    let bw = x2.saturating_sub(x1);
    let bh = y2.saturating_sub(y1);
    if bw < 6 || bh < 6 {
        return ([255, 255, 255], false);
    }

    let mx = bw / 6;
    let my = bh / 6;
    // 按 16 级量化直方图找众数色（偏向亮色/低饱和色）
    let mut buckets: std::collections::HashMap<(u8, u8, u8), (u64, u64, u64, u64)> =
        std::collections::HashMap::new();
    for y in (y1 + my)..(y2 - my) {
        for x in (x1 + mx)..(x2 - mx) {
            let p = img.get_pixel(x, y);
            let key = (p[0] >> 4, p[1] >> 4, p[2] >> 4);
            let entry = buckets.entry(key).or_insert((0, 0, 0, 0));
            entry.0 += 1;
            entry.1 += p[0] as u64;
            entry.2 += p[1] as u64;
            entry.3 += p[2] as u64;
        }
    }

    let best = buckets
        .into_values()
        .max_by_key(|(cnt, r, g, b)| {
            let avg = [(*r / *cnt) as u8, (*g / *cnt) as u8, (*b / *cnt) as u8];
            let lum = luma(avg);
            // 漫画气泡绝大多数是浅白底，给高亮纯白轻微加权避免被大片黑字喧宾夺主
            if lum >= 220 {
                *cnt * 2
            } else {
                *cnt
            }
        });

    if let Some((cnt, r, g, b)) = best {
        let mut avg = [(r / cnt) as u8, (g / cnt) as u8, (b / cnt) as u8];
        let lum = luma(avg);
        // 近纯白直接拉到纯白，避免洗完留下灰印
        if lum >= 238 && avg[0].abs_diff(avg[1]) <= 12 && avg[1].abs_diff(avg[2]) <= 12 {
            avg = [255, 255, 255];
        }
        return (avg, lum < 90);
    }
    ([255, 255, 255], false)
}

/// 智能洗白单个气泡内部文字，同时保护气泡外轮廓黑边。
pub fn clean_bubble(img: &mut RgbaImage, bbox: [u32; 4]) -> CleanedBubble {
    let (img_w, img_h) = img.dimensions();
    let x1 = bbox[0].min(img_w);
    let y1 = bbox[1].min(img_h);
    let x2 = bbox[2].min(img_w);
    let y2 = bbox[3].min(img_h);
    let bw = x2.saturating_sub(x1) as usize;
    let bh = y2.saturating_sub(y1) as usize;

    let (bg_color, is_dark) = estimate_bubble_bg(img, [x1, y1, x2, y2]);
    let default_safe = inset_rect([x1, y1, x2, y2], 0.14);
    if bw < 12 || bh < 12 {
        return CleanedBubble {
            bg_color,
            is_dark,
            safe_rect: default_safe,
        };
    }

    // 1. 标记所有与气泡底色接近的像素（候选气泡内腔）
    let tol = 75u32;
    let mut is_bg = vec![false; bw * bh];
    for ly in 0..bh {
        for lx in 0..bw {
            let p = img.get_pixel(x1 + lx as u32, y1 + ly as u32);
            if color_dist([p[0], p[1], p[2]], bg_color) <= tol {
                is_bg[ly * bw + lx] = true;
            }
        }
    }

    // 2. 从 bbox 四条边向外做 BFS：所有与边界相连的 is_bg 像素属于气泡外（或边缘溢出），标记为 exterior
    let mut exterior = vec![false; bw * bh];
    let mut queue = VecDeque::new();
    for lx in 0..bw {
        for ly in [0, bh - 1] {
            let idx = ly * bw + lx;
            if !exterior[idx] && is_bg[idx] {
                exterior[idx] = true;
                queue.push_back((lx, ly));
            }
        }
    }
    for ly in 0..bh {
        for lx in [0, bw - 1] {
            let idx = ly * bw + lx;
            if !exterior[idx] && is_bg[idx] {
                exterior[idx] = true;
                queue.push_back((lx, ly));
            }
        }
    }
    while let Some((cx, cy)) = queue.pop_front() {
        for (nx, ny) in neighbors4(cx, cy, bw, bh) {
            let idx = ny * bw + nx;
            if !exterior[idx] && is_bg[idx] {
                exterior[idx] = true;
                queue.push_back((nx, ny));
            }
        }
    }

    // 3. 在剩余的内部 is_bg 像素中找最大连通域（即气泡真实内腔，不含外边框）
    let mut interior = vec![false; bw * bh];
    let mut visited = vec![false; bw * bh];
    let mut best_comp: Vec<usize> = Vec::new();
    for start in 0..(bw * bh) {
        if visited[start] || exterior[start] || !is_bg[start] {
            continue;
        }
        let mut comp = Vec::new();
        visited[start] = true;
        queue.push_back((start % bw, start / bw));
        while let Some((cx, cy)) = queue.pop_front() {
            let idx = cy * bw + cx;
            comp.push(idx);
            for (nx, ny) in neighbors4(cx, cy, bw, bh) {
                let nidx = ny * bw + nx;
                if !visited[nidx] && !exterior[nidx] && is_bg[nidx] {
                    visited[nidx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
        if comp.len() > best_comp.len() {
            best_comp = comp;
        }
    }

    // 4. 若成功找到占面积 >= 12% 的气泡内腔，则对其做孔洞填充（把内腔里的所有乱码黑字全部填满）
    let area = bw * bh;
    if best_comp.len() * 100 >= area * 12 {
        for idx in best_comp {
            interior[idx] = true;
        }
        // 从 bbox 四边出发，只穿过 !interior 的像素，凡到不了的都是被气泡内腔包住的文字孔洞
        let mut outside = vec![false; bw * bh];
        for lx in 0..bw {
            for ly in [0, bh - 1] {
                let idx = ly * bw + lx;
                if !outside[idx] && !interior[idx] {
                    outside[idx] = true;
                    queue.push_back((lx, ly));
                }
            }
        }
        for ly in 0..bh {
            for lx in [0, bw - 1] {
                let idx = ly * bw + lx;
                if !outside[idx] && !interior[idx] {
                    outside[idx] = true;
                    queue.push_back((lx, ly));
                }
            }
        }
        while let Some((cx, cy)) = queue.pop_front() {
            for (nx, ny) in neighbors4(cx, cy, bw, bh) {
                let nidx = ny * bw + nx;
                if !outside[nidx] && !interior[nidx] {
                    outside[nidx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }

        // filled = !outside，即完整内腔 + 内部所有乱码文字
        let filled: Vec<bool> = outside.iter().map(|&o| !o).collect();
        // 腐蚀 2px 保护气泡黑边抗锯齿，不啃边框
        let mask = erode(&filled, bw, bh, 2);

        let mut min_x = bw;
        let mut min_y = bh;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut painted = 0usize;
        let fill_px = Rgba([bg_color[0], bg_color[1], bg_color[2], 255]);
        for ly in 0..bh {
            for lx in 0..bw {
                if mask[ly * bw + lx] {
                    img.put_pixel(x1 + lx as u32, y1 + ly as u32, fill_px);
                    min_x = min_x.min(lx);
                    min_y = min_y.min(ly);
                    max_x = max_x.max(lx);
                    max_y = max_y.max(ly);
                    painted += 1;
                }
            }
        }
        if painted * 100 >= area * 8 && max_x > min_x + 8 && max_y > min_y + 8 {
            let inner = [
                x1 + min_x as u32,
                y1 + min_y as u32,
                x1 + max_x as u32 + 1,
                y1 + max_y as u32 + 1,
            ];
            return CleanedBubble {
                bg_color,
                is_dark,
                safe_rect: inset_rect(inner, 0.12),
            };
        }
    }

    // 5. 兜底方案：若气泡无明显封闭边框（如开放式气泡/散落文字），用内缩椭圆柔和洗白
    let fill_px = Rgba([bg_color[0], bg_color[1], bg_color[2], 255]);
    let cx = bw as f32 * 0.5;
    let cy = bh as f32 * 0.5;
    let rx = (bw as f32 * 0.42).max(2.0);
    let ry = (bh as f32 * 0.42).max(2.0);
    for ly in 0..bh {
        for lx in 0..bw {
            let dx = (lx as f32 + 0.5 - cx) / rx;
            let dy = (ly as f32 + 0.5 - cy) / ry;
            let d = dx * dx + dy * dy;
            if d <= 0.85 {
                img.put_pixel(x1 + lx as u32, y1 + ly as u32, fill_px);
            } else if d <= 1.0 {
                let alpha = (1.0 - d) / 0.15;
                let dst = img.get_pixel_mut(x1 + lx as u32, y1 + ly as u32);
                for c in 0..3 {
                    dst[c] = (dst[c] as f32 * (1.0 - alpha) + bg_color[c] as f32 * alpha)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    CleanedBubble {
        bg_color,
        is_dark,
        safe_rect: default_safe,
    }
}

fn inset_rect(r: [u32; 4], ratio: f32) -> [u32; 4] {
    let w = r[2].saturating_sub(r[0]);
    let h = r[3].saturating_sub(r[1]);
    let dx = ((w as f32) * ratio).round() as u32;
    let dy = ((h as f32) * ratio).round() as u32;
    let nx1 = (r[0] + dx).min(r[2].saturating_sub(4));
    let ny1 = (r[1] + dy).min(r[3].saturating_sub(4));
    let nx2 = r[2].saturating_sub(dx).max(nx1 + 4);
    let ny2 = r[3].saturating_sub(dy).max(ny1 + 4);
    [nx1, ny1, nx2, ny2]
}

fn neighbors4(x: usize, y: usize, w: usize, h: usize) -> impl Iterator<Item = (usize, usize)> {
    let mut out = [(0usize, 0usize); 4];
    let mut len = 0usize;
    if x > 0 {
        out[len] = (x - 1, y);
        len += 1;
    }
    if x + 1 < w {
        out[len] = (x + 1, y);
        len += 1;
    }
    if y > 0 {
        out[len] = (x, y - 1);
        len += 1;
    }
    if y + 1 < h {
        out[len] = (x, y + 1);
        len += 1;
    }
    out.into_iter().take(len)
}

fn erode(mask: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    let mut out = vec![false; w * h];
    for y in radius..h.saturating_sub(radius) {
        for x in radius..w.saturating_sub(radius) {
            let mut all = true;
            'check: for dy in (y - radius)..=(y + radius) {
                for dx in (x - radius)..=(x + radius) {
                    if !mask[dy * w + dx] {
                        all = false;
                        break 'check;
                    }
                }
            }
            out[y * w + x] = all;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_bubble_wipes_interior_text_and_preserves_black_border() {
        // 构造一个 100x120 灰色背景图，中间画一个黑框白底气泡，内部涂黑模拟乱码文字
        let mut img = RgbaImage::from_pixel(100, 120, Rgba([160, 160, 160, 255]));
        for y in 15..105 {
            for x in 15..85 {
                let border = x <= 18 || x >= 81 || y <= 18 || y >= 101;
                let px = if border {
                    Rgba([10, 10, 10, 255])
                } else {
                    Rgba([255, 255, 255, 255])
                };
                img.put_pixel(x, y, px);
            }
        }
        // 在气泡中央画一团黑色乱码文字
        for y in 45..75 {
            for x in 35..65 {
                img.put_pixel(x, y, Rgba([20, 20, 20, 255]));
            }
        }

        let res = clean_bubble(&mut img, [10, 10, 90, 110]);
        assert_eq!(res.bg_color, [255, 255, 255]);
        assert!(!res.is_dark);
        // 乱码文字区必须已被洗白
        assert_eq!(*img.get_pixel(50, 60), Rgba([255, 255, 255, 255]));
        // 气泡黑边必须保持完好
        assert_eq!(*img.get_pixel(16, 60), Rgba([10, 10, 10, 255]));
        // 外部灰色背景必须保持完好
        assert_eq!(*img.get_pixel(5, 5), Rgba([160, 160, 160, 255]));
    }
}
