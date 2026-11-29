//! 图生图 / 局部重绘 / 增强用到的图像处理，对应 Python 版 `nai_client.py` 里基于 PIL 的部分。

use super::nai_payload::*;
use crate::util::{get, num_f, py_str, truthy};
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};
use base64::engine::DecodePaddingMode;
use base64::{alphabet, Engine};
use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use serde_json::{json, Value};
use std::io::{Cursor, Read};

fn decode(data: &[u8]) -> Result<DynamicImage, ()> {
    image::load_from_memory(data).map_err(|_| ())
}

fn encode_png(img: &DynamicImage) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png);
    buf
}

/// 透明像素铺白底后转 RGB，公式同 PIL `Image.paste(mask=alpha)`。
pub fn flatten_rgb(data: &[u8], what: &str) -> NaiRes<RgbImage> {
    let img = decode(data).map_err(|_| NaiError::new(400, format!("无法读取{what}")))?;
    if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        let mut out = RgbImage::new(rgba.width(), rgba.height());
        for (x, y, p) in rgba.enumerate_pixels() {
            let a = p[3] as u32;
            let blend = |c: u8| -> u8 {
                let t = c as u32 * a + 255 * (255 - a) + 128;
                (((t >> 8) + t) >> 8) as u8
            };
            out.put_pixel(x, y, Rgb([blend(p[0]), blend(p[1]), blend(p[2])]));
        }
        return Ok(out);
    }
    Ok(img.to_rgb8())
}

pub fn image_to_png(data: &[u8]) -> NaiRes<Vec<u8>> {
    let rgb = flatten_rgb(data, "图片")?;
    Ok(encode_png(&DynamicImage::ImageRgb8(rgb)))
}

fn png_b64(img: &RgbImage) -> String {
    STANDARD.encode(encode_png(&DynamicImage::ImageRgb8(img.clone())))
}

fn luma(p: &[u8]) -> u8 {
    ((p[0] as u32 * 19595 + p[1] as u32 * 38470 + p[2] as u32 * 7471 + 0x8000) >> 16) as u8
}

/// 编辑器存的是不透明黑白图，白即重绘。若透明通道本身有变化，则以不透明处为重绘区。
fn mask_luma(mask: &DynamicImage) -> GrayImage {
    if mask.color().has_alpha() {
        let rgba = mask.to_rgba8();
        let min_alpha = rgba.pixels().map(|p| p[3]).min().unwrap_or(255);
        if min_alpha < 255 {
            let mut out = GrayImage::new(rgba.width(), rgba.height());
            for (x, y, p) in rgba.enumerate_pixels() {
                out.put_pixel(x, y, image::Luma([p[3]]));
            }
            return out;
        }
    }
    let rgb = mask.to_rgb8();
    let mut out = GrayImage::new(rgb.width(), rgb.height());
    for (x, y, p) in rgb.enumerate_pixels() {
        out.put_pixel(x, y, image::Luma([luma(&p.0)]));
    }
    out
}

/// 官方 p0：每个目标像素取源图里对应中心点，不做插值。
fn point_resize(src: &GrayImage, width: u32, height: u32) -> GrayImage {
    let (sw, sh) = src.dimensions();
    let mut out = GrayImage::new(width, height);
    for y in 0..height {
        let sy = (sh - 1).min(((y as f64 + 0.5) * sh as f64 / height as f64) as u32);
        for x in 0..width {
            let sx = (sw - 1).min(((x as f64 + 0.5) * sw as f64 / width as f64) as u32);
            out.put_pixel(x, y, *src.get_pixel(sx, sy));
        }
    }
    out
}

/// 和官网 generateInfill 同一条路径：先缩到 1/8，alpha > 155 才算涂到，再放大回成图尺寸。
/// 返回的 L 图里 255 是要重绘的像素。
pub fn inpaint_mask_luma(mask_bytes: &[u8], width: u32, height: u32) -> NaiRes<GrayImage> {
    let mask = decode(mask_bytes).map_err(|_| NaiError::new(400, "无法读取蒙版"))?;
    let mut small = point_resize(&mask_luma(&mask), (width / 8).max(1), (height / 8).max(1));
    for p in small.pixels_mut() {
        p[0] = if p[0] > 155 { 255 } else { 0 };
    }
    Ok(point_resize(&small, width, height))
}

/// 官网发出去的蒙版是成图原尺寸：重绘处纯白不透明，其余纯黑不透明。
pub fn encode_inpaint_mask(mask_bytes: &[u8], width: u32, height: u32) -> NaiRes<String> {
    let gray = inpaint_mask_luma(mask_bytes, width, height)?;
    let mut rgba = RgbaImage::new(gray.width(), gray.height());
    for (x, y, p) in gray.enumerate_pixels() {
        rgba.put_pixel(
            x,
            y,
            if p[0] != 0 {
                Rgba([255, 255, 255, 255])
            } else {
                Rgba([0, 0, 0, 255])
            },
        );
    }
    Ok(STANDARD.encode(encode_png(&DynamicImage::ImageRgba8(rgba))))
}

/// 官网把 add_original_image 关掉，生成后再把蒙版外的像素贴回原图。
pub fn composite_infill(original: &[u8], generated: &[u8], mask_bytes: &[u8]) -> NaiRes<Vec<u8>> {
    let flat = flatten_rgb(original, "底图")?;
    let (width, height) = (
        fit64(flat.width() as f64) as u32,
        fit64(flat.height() as f64) as u32,
    );
    let mut src = DynamicImage::ImageRgb8(flat).to_rgba8();
    if src.dimensions() != (width, height) {
        src = imageops::resize(&src, width, height, FilterType::Lanczos3);
    }
    let gen = decode(generated).map_err(|_| NaiError::new(502, "无法读取重绘结果"))?;
    let mut gen = gen.to_rgba8();
    if gen.dimensions() != (width, height) {
        gen = imageops::resize(&gen, width, height, FilterType::Lanczos3);
    }
    let mask = inpaint_mask_luma(mask_bytes, width, height)?;
    let mut out = RgbaImage::new(width, height);
    for (x, y, p) in out.enumerate_pixels_mut() {
        *p = if mask.get_pixel(x, y)[0] != 0 {
            *gen.get_pixel(x, y)
        } else {
            *src.get_pixel(x, y)
        };
    }
    Ok(encode_png(&DynamicImage::ImageRgba8(out)))
}

pub fn unzip_images(blob: &[u8]) -> NaiRes<Vec<Vec<u8>>> {
    let mut images = Vec::new();
    if let Ok(mut zf) = zip::ZipArchive::new(Cursor::new(blob)) {
        for i in 0..zf.len() {
            let Ok(mut file) = zf.by_index(i) else {
                continue;
            };
            if file.is_dir() {
                continue;
            }
            let name = file.name().to_lowercase();
            if [".png", ".webp", ".jpg", ".jpeg"]
                .iter()
                .any(|ext| name.ends_with(ext))
            {
                let mut data = Vec::new();
                if file.read_to_end(&mut data).is_ok() {
                    images.push(data);
                }
            }
        }
    }
    if images.is_empty() {
        return Err(NaiError::new(502, "NovelAI 返回的压缩包里没有图片"));
    }
    Ok(images)
}

/// /ai/upscale 可能回 ZIP 也可能直接回 PNG。
pub fn unwrap_image(blob: Vec<u8>) -> NaiRes<Vec<u8>> {
    if blob.starts_with(b"PK") {
        return Ok(unzip_images(&blob)?.remove(0));
    }
    Ok(blob)
}

pub fn decode_image_b64(raw: &str) -> NaiRes<Vec<u8>> {
    let mut text = raw.trim();
    if text.to_lowercase().starts_with("data:") {
        if let Some((_, rest)) = text.split_once(',') {
            text = rest;
        }
    }
    // Python 的 b64decode 会丢弃字母表以外的字符
    let cleaned: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/'))
        .collect();
    let engine = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    engine
        .decode(cleaned.as_bytes())
        .map_err(|_| NaiError::new(502, "无法解码流式图片"))
}

fn clamp_or(body: &Value, key: &str, lo: f64, hi: f64, default: f64) -> f64 {
    clamp_num(get(body, key), lo, hi, default)
}

/// 图生图 / 局部重绘 / 增强：在 build_payload 的基础上换 action 并附上底图与蒙版。
pub fn build_image_payload(
    body: &Value,
    image_bytes: &[u8],
    mask_bytes: Option<&[u8]>,
) -> NaiRes<(Value, Value)> {
    let kind = if truthy(get(body, "kind")) {
        py_str(get(body, "kind"))
    } else {
        "img2img".into()
    };
    if !IMAGE_KINDS.contains(&kind.as_str()) {
        return Err(NaiError::new(400, "不支持的图片任务类型"));
    }
    let mask_bytes = mask_bytes.filter(|m| !m.is_empty());
    if kind == "infill" && mask_bytes.is_none() {
        return Err(NaiError::new(400, "局部重绘需要蒙版"));
    }
    let mut src = flatten_rgb(image_bytes, "底图")?;
    let mut work = body.clone();
    let mut enh: Option<EnhanceParams> = None;
    let (strength, noise, width, height);
    if kind == "enhance" {
        let e = enhance_params(body);
        work["nSamples"] = json!(1);
        strength = e.strength;
        noise = e.noise;
        width = fit64(src.width() as f64 * e.scale);
        height = fit64(src.height() as f64 * e.scale);
        enh = Some(e);
    } else if kind == "variation" {
        work["nSamples"] = json!(VARIATION_SAMPLES);
        work["seed"] = json!(-1);
        strength = clamp_or(body, "strength", 0.01, 0.99, VARIATION_STRENGTH);
        noise = clamp_or(body, "noise", 0.0, 0.99, VARIATION_NOISE);
        width = fit64(src.width() as f64);
        height = fit64(src.height() as f64);
    } else {
        strength = clamp_or(body, "strength", 0.01, 0.99, 0.7);
        noise = clamp_or(body, "noise", 0.0, 0.99, 0.0);
        width = fit64(src.width() as f64);
        height = fit64(src.height() as f64);
    }
    if kind == "infill" {
        // 蒸馏的节约模型没有 inpainting 版本，局部重绘一律走 V5 Full / Curated。
        work["effort"] = json!("high");
        if work.get("model").and_then(|m| m.as_str()) == Some(MEDIUM_MODEL) {
            work["model"] = json!(FULL_MODEL);
        }
    }
    work["width"] = json!(width);
    work["height"] = json!(height);
    let (mut payload, mut meta) = build_payload(&work)?;
    if src.dimensions() != (width as u32, height as u32) {
        src = imageops::resize(&src, width as u32, height as u32, FilterType::Lanczos3);
    }
    let seed = payload["parameters"]["seed"].clone();
    {
        let params = &mut payload["parameters"];
        params["image"] = json!(png_b64(&src));
        params["strength"] = num_f(strength);
        params["noise"] = num_f(noise);
        params["extra_noise_seed"] = seed;
        params["add_original_image"] = json!(true);
    }
    payload["action"] = json!(if kind == "infill" {
        "infill"
    } else {
        "img2img"
    });
    if kind == "infill" {
        // 官网在请求里关掉这项，生成完再自己把蒙版外贴回原图。开着会把笔刷形状涂成色块。
        let strength_i = clamp_or(body, "inpaintStrength", 0.01, 1.0, 1.0);
        let params = &mut payload["parameters"];
        params["add_original_image"] = json!(false);
        params["mask"] = json!(encode_inpaint_mask(
            mask_bytes.unwrap_or(&[]),
            width as u32,
            height as u32
        )?);
        params["inpaintImg2ImgStrength"] = num_f(strength_i);
        let model = format!(
            "{}{}",
            payload["model"].as_str().unwrap_or(""),
            INPAINT_SUFFIX
        );
        payload["model"] = json!(model);
        meta["model"] = json!(model);
        meta["inpaintStrength"] = num_f(strength_i);
    }
    if let Some(e) = &enh {
        if e.upscale_amount == "1.5x" {
            let input = format!(
                "{}, {}",
                payload["input"].as_str().unwrap_or(""),
                ENHANCE_TAIL
            );
            payload["input"] = json!(input);
            payload["parameters"]["v4_prompt"]["caption"]["base_caption"] = json!(input);
        }
    }
    // meta 里的 v4Prompt 在 build_payload 里已经是追加 ENHANCE_TAIL 之前的副本，与 Python 版一致。
    meta["requestType"] = json!(kind);
    meta["strength"] = num_f(strength);
    meta["noise"] = num_f(noise);
    meta["width"] = json!(width);
    meta["height"] = json!(height);
    meta["sourceHash"] = json!(if truthy(get(body, "imageHash")) {
        py_str(get(body, "imageHash"))
    } else {
        String::new()
    });
    if let Some(e) = &enh {
        meta["magnitude"] = json!(e.magnitude);
        meta["upscaleAmount"] = json!(e.upscale_amount);
        meta["postUpscale"] = json!(0);
        if e.upscaled_enhance {
            payload["parameters"]["upscaled_enhance"] = json!(true);
            meta["upscaledEnhance"] = json!(true);
        }
    }
    Ok((payload, meta))
}

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn build_itxt_chunk(keyword: &[u8], utf8_text: &str) -> Vec<u8> {
    let mut data = Vec::with_capacity(keyword.len() + 5 + utf8_text.len());
    data.extend_from_slice(keyword);
    data.push(0); // null separator
    data.push(0); // compression flag: uncompressed
    data.push(0); // compression method
    data.push(0); // empty language tag + null
    data.push(0); // empty translated keyword + null
    data.extend_from_slice(utf8_text.as_bytes());

    let chunk_type = *b"iTXt";
    let crc = png_crc32(&chunk_type, &data);
    let mut chunk = Vec::with_capacity(12 + data.len());
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(&chunk_type);
    chunk.extend_from_slice(&data);
    chunk.extend_from_slice(&crc.to_be_bytes());
    chunk
}

fn decode_text_chunk(chunk_type: &[u8], data: &[u8]) -> Option<(String, String)> {
    let nul = data.iter().position(|&b| b == 0)?;
    let key = String::from_utf8_lossy(&data[..nul]).into_owned();
    let rest = &data[nul + 1..];
    match chunk_type {
        b"tEXt" => Some((key, String::from_utf8_lossy(rest).into_owned())),
        b"iTXt" => {
            if rest.len() < 2 || rest[0] != 0 {
                return None;
            }
            let mut p = 2;
            for _ in 0..2 {
                if let Some(rel) = rest[p..].iter().position(|&b| b == 0) {
                    p += rel + 1;
                } else {
                    p = rest.len();
                }
            }
            Some((key, String::from_utf8_lossy(&rest[p..]).into_owned()))
        }
        _ => None,
    }
}

fn text_chunk_keyword<'a>(chunk_type: &[u8], data: &'a [u8]) -> Option<&'a [u8]> {
    if !matches!(chunk_type, b"tEXt" | b"iTXt" | b"zTXt") {
        return None;
    }
    let nul = data.iter().position(|&b| b == 0)?;
    Some(&data[..nul])
}

fn overwrite_comment_with_workbench(comment: &mut Value, workbench_meta: &Value) {
    let Some(obj) = comment.as_object_mut() else {
        return;
    };
    let wb_prompt = workbench_meta
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let wb_uc = workbench_meta.get("uc").and_then(Value::as_str);
    let wb_chars = workbench_meta.get("characters").and_then(Value::as_array);

    if let Some(p) = wb_prompt {
        obj.insert("prompt".into(), json!(p));
        if let Some(cap) = obj
            .get_mut("v4_prompt")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.get_mut("caption"))
            .and_then(Value::as_object_mut)
        {
            cap.insert("base_caption".into(), json!(p));
        }
    }
    if let Some(u) = wb_uc {
        if obj.contains_key("uc") || !obj.contains_key("negative_prompt") {
            obj.insert("uc".into(), json!(u));
        }
        if obj.contains_key("negative_prompt") {
            obj.insert("negative_prompt".into(), json!(u));
        }
        if let Some(cap) = obj
            .get_mut("v4_negative_prompt")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.get_mut("caption"))
            .and_then(Value::as_object_mut)
        {
            cap.insert("base_caption".into(), json!(u));
        }
    }
    if let Some(chars) = wb_chars {
        if let Some(caps) = obj
            .get_mut("v4_prompt")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.get_mut("caption"))
            .and_then(Value::as_object_mut)
            .and_then(|c| c.get_mut("char_captions"))
            .and_then(Value::as_array_mut)
        {
            for (i, cap) in caps.iter_mut().enumerate() {
                if let (Some(src), Some(dst)) = (chars.get(i), cap.as_object_mut()) {
                    if let Some(cp) = src.get("prompt").and_then(Value::as_str) {
                        dst.insert("char_caption".into(), json!(cp));
                    }
                }
            }
        }
        if let Some(caps) = obj
            .get_mut("v4_negative_prompt")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.get_mut("caption"))
            .and_then(Value::as_object_mut)
            .and_then(|c| c.get_mut("char_captions"))
            .and_then(Value::as_array_mut)
        {
            for (i, cap) in caps.iter_mut().enumerate() {
                if let (Some(src), Some(dst)) = (chars.get(i), cap.as_object_mut()) {
                    if let Some(cu) = src.get("uc").and_then(Value::as_str) {
                        dst.insert("char_caption".into(), json!(cu));
                    }
                }
            }
        }
        if let Some(cp_list) = obj
            .get_mut("characterPrompts")
            .and_then(Value::as_array_mut)
        {
            for (i, item) in cp_list.iter_mut().enumerate() {
                if let (Some(src), Some(dst)) = (chars.get(i), item.as_object_mut()) {
                    if let Some(cp) = src.get("prompt").and_then(Value::as_str) {
                        dst.insert("prompt".into(), json!(cp));
                    }
                    if let Some(cu) = src.get("uc").and_then(Value::as_str) {
                        dst.insert("uc".into(), json!(cu));
                    }
                }
            }
        }
    }
}

/// 直接用工作台的原始分组提示词（`[[#分组名|...]]`、`§` 等）覆盖 PNG 中 NAI 官方的
/// `Description` 与 `Comment` 文本块（以 UTF-8 `iTXt` 写入），其余官方参数与像素保持不变。
pub fn embed_workbench_meta(png: &[u8], workbench_meta: &Value) -> Vec<u8> {
    if !workbench_meta.is_object() || png.len() < 8 || png[..8] != PNG_SIGNATURE {
        return png.to_vec();
    }
    let wb_prompt = workbench_meta
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let wb_uc = workbench_meta
        .get("uc")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let has_chars = workbench_meta
        .get("characters")
        .and_then(Value::as_array)
        .map(|arr| !arr.is_empty())
        .unwrap_or(false);
    if wb_prompt.is_none() && wb_uc.is_none() && !has_chars {
        return png.to_vec();
    }

    // 第一遍：读取原有 Comment JSON（若存在）
    let mut existing_comment: Option<Value> = None;
    let mut scan = 8usize;
    while scan + 12 <= png.len() {
        let len = u32::from_be_bytes([png[scan], png[scan + 1], png[scan + 2], png[scan + 3]])
            as usize;
        let chunk_type = &png[scan + 4..scan + 8];
        let data_start = scan + 8;
        let Some(chunk_end) = data_start.checked_add(len).and_then(|v| v.checked_add(4)) else {
            return png.to_vec();
        };
        if chunk_end > png.len() {
            return png.to_vec();
        }
        if let Some((key, text)) = decode_text_chunk(chunk_type, &png[data_start..data_start + len])
        {
            if key == "Comment" && existing_comment.is_none() {
                if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                    if parsed.is_object() {
                        existing_comment = Some(parsed);
                    }
                }
            }
        }
        scan = chunk_end;
        if chunk_type == b"IEND" {
            break;
        }
    }

    let mut comment = existing_comment.unwrap_or_else(|| json!({}));
    overwrite_comment_with_workbench(&mut comment, workbench_meta);
    let Ok(comment_json) = serde_json::to_string(&comment) else {
        return png.to_vec();
    };

    let desc_chunk = wb_prompt.map(|p| build_itxt_chunk(b"Description", p));
    let comment_chunk = build_itxt_chunk(b"Comment", &comment_json);

    let extra_len = comment_chunk.len() + desc_chunk.as_ref().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(png.len() + extra_len);
    out.extend_from_slice(&PNG_SIGNATURE);
    let mut offset = 8usize;
    let mut inserted = false;
    while offset + 12 <= png.len() {
        let len = u32::from_be_bytes([
            png[offset],
            png[offset + 1],
            png[offset + 2],
            png[offset + 3],
        ]) as usize;
        let chunk_type = &png[offset + 4..offset + 8];
        let data_start = offset + 8;
        let Some(chunk_end) = data_start.checked_add(len).and_then(|v| v.checked_add(4)) else {
            return png.to_vec();
        };
        if chunk_end > png.len() {
            return png.to_vec();
        }
        let data = &png[data_start..data_start + len];
        if let Some(kw) = text_chunk_keyword(chunk_type, data) {
            if kw == b"Comment"
                || kw == b"WorkbenchMeta"
                || (kw == b"Description" && desc_chunk.is_some())
            {
                offset = chunk_end;
                continue;
            }
        }
        if chunk_type == b"IEND" && !inserted {
            if let Some(ref dc) = desc_chunk {
                out.extend_from_slice(dc);
            }
            out.extend_from_slice(&comment_chunk);
            inserted = true;
        }
        out.extend_from_slice(&png[offset..chunk_end]);
        offset = chunk_end;
        if chunk_type == b"IEND" {
            if offset < png.len() {
                out.extend_from_slice(&png[offset..]);
            }
            break;
        }
    }
    if !inserted {
        return png.to_vec();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_text_chunk(keyword: &[u8], text: &str) -> Vec<u8> {
        let mut data = Vec::with_capacity(keyword.len() + 1 + text.len());
        data.extend_from_slice(keyword);
        data.push(0);
        data.extend_from_slice(text.as_bytes());
        let chunk_type = *b"tEXt";
        let crc = png_crc32(&chunk_type, &data);
        let mut chunk = Vec::with_capacity(12 + data.len());
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(&chunk_type);
        chunk.extend_from_slice(&data);
        chunk.extend_from_slice(&crc.to_be_bytes());
        chunk
    }

    fn insert_before_iend(png: &[u8], extra: &[u8]) -> Vec<u8> {
        let iend_len = 12;
        let mut out = Vec::with_capacity(png.len() + extra.len());
        out.extend_from_slice(&png[..png.len() - iend_len]);
        out.extend_from_slice(extra);
        out.extend_from_slice(&png[png.len() - iend_len..]);
        out
    }

    #[test]
    fn embed_workbench_meta_overwrites_official_description_and_comment() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 255])));
        let base_png = encode_png(&img);
        let official_comment = json!({
            "prompt": "artist:foo, 1girl, solo",
            "uc": "lowres",
            "steps": 28,
            "sampler": "k_euler_ancestral",
            "v4_prompt": {
                "caption": {
                    "base_caption": "artist:foo, 1girl, solo",
                    "char_captions": [{"char_caption": "white dress", "centers": [{"x": 0.5, "y": 0.5}]}]
                }
            },
            "v4_negative_prompt": {
                "caption": {
                    "base_caption": "lowres",
                    "char_captions": [{"char_caption": "", "centers": [{"x": 0.5, "y": 0.5}]}]
                }
            }
        });
        let mut extra = Vec::new();
        extra.extend_from_slice(&build_text_chunk(b"Software", "NovelAI"));
        extra.extend_from_slice(&build_text_chunk(b"Description", "artist:foo, 1girl, solo"));
        extra.extend_from_slice(&build_text_chunk(b"Comment", &official_comment.to_string()));
        let nai_png = insert_before_iend(&base_png, &extra);

        let wb = json!({
            "version": 1,
            "prompt": "[[#画师串|artist:foo]]§[[#人物外貌|1girl, solo]]",
            "uc": "[[#画质|lowres]]",
            "characters": [{"prompt": "[[#服装|white dress]]", "uc": "[[#负向|bad]]", "x": 0.5, "y": 0.5}]
        });
        let rewritten = embed_workbench_meta(&nai_png, &wb);
        let decoded = image::load_from_memory(&rewritten).expect("rewritten png should decode");
        assert_eq!(decoded.width(), 2);
        assert_eq!(decoded.height(), 2);

        // 读取重写后的文本块确认覆盖成功且官方参数（steps/Software）保留
        let mut fields = std::collections::HashMap::new();
        let mut off = 8usize;
        while off + 12 <= rewritten.len() {
            let len = u32::from_be_bytes([
                rewritten[off],
                rewritten[off + 1],
                rewritten[off + 2],
                rewritten[off + 3],
            ]) as usize;
            let ct = &rewritten[off + 4..off + 8];
            if let Some((k, v)) = decode_text_chunk(ct, &rewritten[off + 8..off + 8 + len]) {
                fields.insert(k, v);
            }
            off += 12 + len;
            if ct == b"IEND" {
                break;
            }
        }
        assert_eq!(fields.get("Software").map(String::as_str), Some("NovelAI"));
        assert_eq!(
            fields.get("Description").map(String::as_str),
            Some("[[#画师串|artist:foo]]§[[#人物外貌|1girl, solo]]")
        );
        let parsed_comment: Value = serde_json::from_str(fields.get("Comment").unwrap()).unwrap();
        assert_eq!(parsed_comment["steps"], 28);
        assert_eq!(
            parsed_comment["prompt"],
            "[[#画师串|artist:foo]]§[[#人物外貌|1girl, solo]]"
        );
        assert_eq!(parsed_comment["uc"], "[[#画质|lowres]]");
        assert_eq!(
            parsed_comment["v4_prompt"]["caption"]["char_captions"][0]["char_caption"],
            "[[#服装|white dress]]"
        );
        assert_eq!(
            parsed_comment["v4_negative_prompt"]["caption"]["char_captions"][0]["char_caption"],
            "[[#负向|bad]]"
        );
    }
}
