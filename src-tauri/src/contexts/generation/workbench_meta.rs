//! 工作台提示词格式（`workbenchMeta`）统一模块。
//!
//! 工作台提示词支持 `[[#分组名|内容]]` 内联分组与 `§` 分隔符，NovelAI 只认纯文本，
//! 因此一次生图请求里同时存在两份提示词：
//! - 顶层 `prompt` / `uc` / `characters`：去掉分组后的纯文本，真正发给 NovelAI；
//! - `workbenchMeta`：保留分组语法的原始文本，出图后写回 PNG 的 `Description` / `Comment`，
//!   让图库、导入生图室、复用任务时都能还原成项目提示词格式。
//!
//! 所有生图入口（前端 `formToPayload`、Agent `NovelAI` / `NovelAIInpaint` 工具等）
//! 都应通过本模块构造 / 读取 `workbenchMeta`，避免出现某些路径漏带导致 PNG 不被覆盖的问题。

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};

/// 请求体 / 任务元数据中承载原始分组提示词的字段名（与前端 `formToPayload` 保持一致）。
pub const FIELD: &str = "workbenchMeta";
/// `workbenchMeta` 结构版本号。
pub const VERSION: i64 = 1;

// ---------------------------------------------------------------------------
// 分组语法剥离
// ---------------------------------------------------------------------------

/// 剥离 `[[#分组名|内容]]` 分组外壳，并把 `§` 分隔符转为 `, `（与前端 `stripPromptGroups` 等价）。
pub fn strip_prompt_groups(text: &str) -> String {
    static ADJ_RE: OnceLock<Regex> = OnceLock::new();
    static SEP_RE: OnceLock<Regex> = OnceLock::new();
    static GROUP_RE: OnceLock<Regex> = OnceLock::new();
    static DUP_COMMA_RE: OnceLock<Regex> = OnceLock::new();
    static DOT_COMMA_RE: OnceLock<Regex> = OnceLock::new();

    let adj_re = ADJ_RE.get_or_init(|| {
        Regex::new(r"\]\]\s*§+\s*\[\[#|\]\]\s*\n+\s*\[\[#|\]\]\[\[#").expect("valid adj regex")
    });
    let sep_re = SEP_RE.get_or_init(|| Regex::new(r"\s*§+\s*").expect("valid sep regex"));
    let group_re = GROUP_RE.get_or_init(|| {
        Regex::new(r"\[\[#[^|\[\]\r\n]+\|(?s:(.*?))\]\]").expect("valid prompt group regex")
    });
    let dup_comma = DUP_COMMA_RE.get_or_init(|| Regex::new(r",\s*,+").expect("valid comma regex"));
    let dot_comma = DOT_COMMA_RE.get_or_init(|| Regex::new(r"\.\s*,").expect("valid dot regex"));

    let mut out = adj_re.replace_all(text, "]], [[#").into_owned();
    out = sep_re.replace_all(&out, ", ").into_owned();
    loop {
        let next = group_re.replace_all(&out, "$1").into_owned();
        if next == out {
            break;
        }
        out = next;
    }
    out = dup_comma.replace_all(&out, ", ").into_owned();
    dot_comma.replace_all(&out, ".").into_owned()
}

// ---------------------------------------------------------------------------
// 构造 / 读取 workbenchMeta
// ---------------------------------------------------------------------------

/// 一个角色槽的原始（含分组）提示词。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawCharacter {
    pub prompt: String,
    pub uc: String,
    pub x: f64,
    pub y: f64,
}

impl RawCharacter {
    /// 从 `{prompt, uc, x, y}` 形式的 JSON 读取，坐标缺省 0.5 并限制在 0~1。
    pub fn from_value(v: &Value) -> Option<Self> {
        let prompt = v.get("prompt").and_then(Value::as_str)?.trim().to_string();
        Some(Self {
            prompt,
            uc: v.get("uc").and_then(Value::as_str).unwrap_or("").to_string(),
            x: v.get("x").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0),
            y: v.get("y").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0),
        })
    }

    /// 发给 NovelAI 的纯文本角色槽。
    pub fn to_request_value(&self) -> Value {
        json!({
            "prompt": strip_prompt_groups(&self.prompt),
            "uc": strip_prompt_groups(&self.uc),
            "x": self.x,
            "y": self.y,
        })
    }

    fn to_meta_value(&self) -> Value {
        json!({ "prompt": self.prompt, "uc": self.uc, "x": self.x, "y": self.y })
    }
}

/// 一次生图请求的原始（含分组）提示词集合。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkbenchPrompt {
    pub prompt: String,
    pub uc: String,
    pub characters: Vec<RawCharacter>,
}

impl WorkbenchPrompt {
    /// 发给 NovelAI 的纯文本主提示词。
    pub fn request_prompt(&self) -> String {
        strip_prompt_groups(&self.prompt)
    }

    /// 发给 NovelAI 的纯文本全局负向词。
    pub fn request_uc(&self) -> String {
        strip_prompt_groups(&self.uc)
    }

    /// 只保留剥离后提示词非空的角色槽，保证与后端 `nai_payload::characters` 过滤结果、
    /// 以及 PNG 中 `v4_prompt.caption.char_captions` 的下标一一对应。
    pub fn retain_valid_characters(&mut self) {
        self.characters
            .retain(|c| !strip_prompt_groups(&c.prompt).trim().is_empty());
    }

    /// 发给 NovelAI 的纯文本角色槽列表（与 `characters` 下标一一对应）。
    pub fn request_characters(&self) -> Vec<Value> {
        self.characters.iter().map(RawCharacter::to_request_value).collect()
    }

    /// 序列化为 `workbenchMeta` 对象。
    pub fn to_value(&self) -> Value {
        json!({
            "version": VERSION,
            "prompt": self.prompt,
            "uc": self.uc,
            "characters": self.characters.iter().map(RawCharacter::to_meta_value).collect::<Vec<_>>(),
        })
    }

    /// 写入请求体的 `workbenchMeta` 字段。
    pub fn attach_to(&self, payload: &mut Value) {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(FIELD.into(), self.to_value());
        }
    }

    /// 写入 `Map` 形式请求体的 `workbenchMeta` 字段。
    pub fn attach_to_map(&self, payload: &mut Map<String, Value>) {
        payload.insert(FIELD.into(), self.to_value());
    }
}

/// 取请求体 / 任务元数据中的 `workbenchMeta` 对象。
pub fn get(payload: &Value) -> Option<&Value> {
    payload.get(FIELD).filter(|v| v.is_object())
}

/// 读取历史请求体中某个提示词字段的原始（含分组）文本：
/// 优先 `workbenchMeta[key]`，否则退回顶层 `key`（老任务 / 外部导入图只有纯文本）。
pub fn raw_text_of(payload: &Value, key: &str) -> Option<String> {
    let pick = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    pick(get(payload).and_then(|wb| wb.get(key))).or_else(|| pick(payload.get(key)))
}

/// 读取历史请求体中的原始角色槽：优先 `workbenchMeta.characters`，否则退回顶层 `characters`。
pub fn raw_characters_of(payload: &Value) -> Option<Vec<Value>> {
    get(payload)
        .and_then(|wb| wb.get("characters"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .or_else(|| payload.get("characters").and_then(Value::as_array))
        .cloned()
}

// ---------------------------------------------------------------------------
// 写回 PNG
// ---------------------------------------------------------------------------

/// 若任务元数据带有 `workbenchMeta`，则用其覆盖 PNG 文本块；否则原样返回。
pub fn apply_to_png(png: Vec<u8>, meta: &Value) -> Vec<u8> {
    match get(meta) {
        Some(wb) => embed_workbench_meta(&png, wb),
        None => png,
    }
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
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    fn encode_png(img: &DynamicImage) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).expect("encode png");
        buf.into_inner()
    }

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
    fn strip_prompt_groups_removes_shell_and_separator() {
        assert_eq!(
            strip_prompt_groups("[[#画师串|artist:foo]]§[[#人物外貌|1girl, solo]]"),
            "artist:foo, 1girl, solo"
        );
        assert_eq!(strip_prompt_groups("plain, tags"), "plain, tags");
    }

    #[test]
    fn workbench_prompt_builds_request_and_meta() {
        let mut wb = WorkbenchPrompt {
            prompt: "[[#画师串|artist:foo]]§[[#人物|1girl]]".into(),
            uc: "[[#画质|lowres]]".into(),
            characters: vec![
                RawCharacter { prompt: "[[#服装|white dress]]".into(), uc: "".into(), x: 0.3, y: 0.5 },
                RawCharacter { prompt: "[[#空|]]".into(), uc: "".into(), x: 0.5, y: 0.5 },
            ],
        };
        wb.retain_valid_characters();
        assert_eq!(wb.characters.len(), 1);
        assert_eq!(wb.request_prompt(), "artist:foo, 1girl");
        assert_eq!(wb.request_uc(), "lowres");
        assert_eq!(wb.request_characters()[0]["prompt"], "white dress");

        let mut payload = json!({ "prompt": wb.request_prompt() });
        wb.attach_to(&mut payload);
        assert_eq!(
            raw_text_of(&payload, "prompt").as_deref(),
            Some("[[#画师串|artist:foo]]§[[#人物|1girl]]")
        );
        assert_eq!(
            raw_characters_of(&payload).unwrap()[0]["prompt"],
            "[[#服装|white dress]]"
        );
        // 老任务没有 workbenchMeta 时退回顶层纯文本
        assert_eq!(
            raw_text_of(&json!({ "prompt": "a, b" }), "prompt").as_deref(),
            Some("a, b")
        );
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
