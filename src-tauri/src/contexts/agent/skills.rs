//! 本地渐进式披露 Skills 存储引擎。
//!
//! 技能以文件夹形式存放在 `<data_dir>/skills/<skill-id>/` 下：
//! - `SKILL.md`：主指令文件，顶部可选 YAML frontmatter（`name`, `description`, `enabled`, `always_on`, `tags`）；
//! - 任意附属子文档（如 `references/*.md`、`examples/*.md`、`templates/*`），
//!   供模型通过 `ReadSkill(skill_id, resource_path)` 按需读取，避免无谓消耗上下文窗口。

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::error::{AppError, AppResult};

pub const SKILL_MAIN_FILE: &str = "SKILL.md";
pub const BUILTIN_MULTI_PANEL_COMIC_SKILL_ID: &str = "multi-panel-comic";
const MAX_RESOURCE_FILES: usize = 128;
const MAX_RESOURCE_BYTES: usize = 256 * 1024;
const MAX_READ_CHARS: usize = 32_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub always_on: bool,
    pub tags: Vec<String>,
    pub resource_files: Vec<String>,
    pub dir_path: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDetail {
    pub summary: SkillSummary,
    pub body: String,
    pub raw_content: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedSkillDoc {
    pub name: Option<String>,
    pub description: Option<String>,
    pub enabled: bool,
    pub always_on: bool,
    pub tags: Vec<String>,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSkillInput {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub always_on: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub body: String,
}

fn default_true() -> bool {
    true
}

fn io_err(msg: impl std::fmt::Display, e: std::io::Error) -> AppError {
    AppError::Io(std::io::Error::new(e.kind(), format!("{msg}: {e}")))
}

pub struct SkillStore {
    root: PathBuf,
}

impl SkillStore {
    pub fn new(root: PathBuf) -> Self {
        let _ = fs::create_dir_all(&root);
        Self { root }
    }

    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    pub fn ensure_root(&self) -> AppResult<&Path> {
        fs::create_dir_all(&self.root).map_err(|e| io_err("创建 skills 目录失败", e))?;
        Ok(&self.root)
    }

    /// 首次启动时播种内置技能（仅在对应 `SKILL.md` 不存在时写入，不覆盖用户后续修改）。
    pub fn ensure_builtin_skills(&self) -> AppResult<()> {
        self.ensure_root()?;
        let comic_dir = self.root.join(BUILTIN_MULTI_PANEL_COMIC_SKILL_ID);
        if !comic_dir.join(SKILL_MAIN_FILE).is_file() {
            let _ = self.save_skill(&SaveSkillInput {
                id: BUILTIN_MULTI_PANEL_COMIC_SKILL_ID.to_string(),
                name: "多格整页漫画分镜".to_string(),
                description: "NSFW 4–6 格整页成人漫画分镜编排、细白沟纯矩形网格与破格构图、分格像素预算、跨格电影剪辑及坏格高清修补规范。".to_string(),
                enabled: true,
                always_on: false,
                tags: vec!["comic".into(), "multi-panel".into(), "storyboard".into()],
                body: BUILTIN_MULTI_PANEL_COMIC_BODY.to_string(),
            })?;
        }
        Ok(())
    }

    /// 扫描 `<data_dir>/skills/` 下所有包含 `SKILL.md` 的合法技能目录。
    pub fn list_skills(&self) -> AppResult<Vec<SkillSummary>> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(&self.root).map_err(|e| io_err("读取 skills 目录失败", e))?;
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(id) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if id.starts_with('.') || validate_skill_id(id).is_err() {
                continue;
            }
            let skill_md = path.join(SKILL_MAIN_FILE);
            if !skill_md.is_file() {
                continue;
            }
            if let Ok(detail) = self.read_skill_dir(id, &path) {
                out.push(detail.summary);
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// 读取指定 Skill 的完整信息（含 `SKILL.md` 正文与附属资源相对路径清单）。
    pub fn get_skill(&self, skill_id: &str) -> AppResult<SkillDetail> {
        let id = validate_skill_id(skill_id)?;
        let dir = self.root.join(&id);
        let skill_md = dir.join(SKILL_MAIN_FILE);
        if !skill_md.is_file() {
            return Err(AppError::NotFound(format!("未找到 Skill `{id}`")));
        }
        self.read_skill_dir(&id, &dir)
    }

    /// 创建或更新一个 Skill（写入 `<skills_root>/<id>/SKILL.md`）。
    pub fn save_skill(&self, input: &SaveSkillInput) -> AppResult<SkillDetail> {
        let id = validate_skill_id(&input.id)?;
        let name = input.name.trim();
        let final_name = if name.is_empty() { id.as_str() } else { name };
        self.ensure_root()?;
        let dir = self.root.join(&id);
        fs::create_dir_all(&dir).map_err(|e| io_err("创建 Skill 目录失败", e))?;
        let raw = format_skill_markdown(
            final_name,
            input.description.trim(),
            input.enabled,
            input.always_on,
            &input.tags,
            &input.body,
        );
        fs::write(dir.join(SKILL_MAIN_FILE), raw.as_bytes())
            .map_err(|e| io_err("写入 SKILL.md 失败", e))?;
        self.read_skill_dir(&id, &dir)
    }

    /// 删除整个 Skill 目录。
    pub fn delete_skill(&self, skill_id: &str) -> AppResult<()> {
        let id = validate_skill_id(skill_id)?;
        let dir = self.root.join(&id);
        if !dir.exists() {
            return Ok(());
        }
        fs::remove_dir_all(&dir).map_err(|e| io_err(format!("删除 Skill `{id}` 失败"), e))?;
        Ok(())
    }

    /// 按需读取 Skill 目录下的附属文本资源（Level 3 渐进式披露）。
    pub fn read_resource(&self, skill_id: &str, resource_path: &str) -> AppResult<String> {
        let id = validate_skill_id(skill_id)?;
        let rel = normalize_resource_rel_path(resource_path)?;
        let dir = self.root.join(&id);
        if !dir.is_dir() {
            return Err(AppError::NotFound(format!("未找到 Skill `{id}`")));
        }
        let target = dir.join(&rel);
        if !target.is_file() {
            return Err(AppError::NotFound(format!(
                "Skill `{id}` 中不存在附属文件 `{}`",
                rel_to_posix(&rel)
            )));
        }
        ensure_within_dir(&dir, &target)?;
        let meta = fs::metadata(&target).map_err(|e| io_err("读取附属文件元信息失败", e))?;
        if meta.len() as usize > MAX_RESOURCE_BYTES {
            return Err(AppError::Invalid(format!(
                "附属文件过大（{} 字节，上限 {} 字节），请精简或拆分文档",
                meta.len(),
                MAX_RESOURCE_BYTES
            )));
        }
        let bytes = fs::read(&target).map_err(|e| io_err("读取附属文件失败", e))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| AppError::Invalid("附属文件不是有效的 UTF-8 文本文件".into()))?;
        Ok(truncate_chars(&text, MAX_READ_CHARS))
    }

    /// 创建或更新 Skill 目录下的附属文本资源（如 `references/guide.md`）。
    pub fn save_resource(
        &self,
        skill_id: &str,
        resource_path: &str,
        content: &str,
    ) -> AppResult<SkillDetail> {
        let id = validate_skill_id(skill_id)?;
        let rel = normalize_resource_rel_path(resource_path)?;
        if rel == Path::new(SKILL_MAIN_FILE) {
            return Err(AppError::Invalid(
                "请使用 save_skill 编辑主文件 SKILL.md".into(),
            ));
        }
        let dir = self.root.join(&id);
        if !dir.join(SKILL_MAIN_FILE).is_file() {
            return Err(AppError::NotFound(format!("未找到 Skill `{id}`")));
        }
        let target = dir.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| io_err("创建附属资源子目录失败", e))?;
        }
        fs::write(&target, content.as_bytes()).map_err(|e| io_err("写入附属文件失败", e))?;
        ensure_within_dir(&dir, &target)?;
        self.read_skill_dir(&id, &dir)
    }

    /// 删除 Skill 目录下的附属文件。
    pub fn delete_resource(&self, skill_id: &str, resource_path: &str) -> AppResult<SkillDetail> {
        let id = validate_skill_id(skill_id)?;
        let rel = normalize_resource_rel_path(resource_path)?;
        if rel == Path::new(SKILL_MAIN_FILE) {
            return Err(AppError::Invalid(
                "不能通过 delete_resource 删除主文件 SKILL.md".into(),
            ));
        }
        let dir = self.root.join(&id);
        let target = dir.join(&rel);
        if target.is_file() {
            ensure_within_dir(&dir, &target)?;
            fs::remove_file(&target).map_err(|e| io_err("删除附属文件失败", e))?;
        }
        self.read_skill_dir(&id, &dir)
    }

    fn read_skill_dir(&self, id: &str, dir: &Path) -> AppResult<SkillDetail> {
        let main_path = dir.join(SKILL_MAIN_FILE);
        let raw_content =
            fs::read_to_string(&main_path).map_err(|e| io_err("读取 SKILL.md 失败", e))?;
        let parsed = parse_skill_markdown(&raw_content);
        let name = parsed
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| id.to_string());
        let description = parsed
            .description
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| infer_description_from_body(&parsed.body));
        let resource_files = collect_resource_files(dir);
        let updated_at = fs::metadata(&main_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let summary = SkillSummary {
            id: id.to_string(),
            name,
            description,
            enabled: parsed.enabled,
            always_on: parsed.always_on,
            tags: parsed.tags,
            resource_files,
            dir_path: dir.to_string_lossy().to_string(),
            updated_at,
        };
        Ok(SkillDetail {
            summary,
            body: parsed.body,
            raw_content,
        })
    }
}

/// 校验 Skill 目录名 / ID（仅允许 ASCII 字母、数字、`-`、`_`，最长 64 字符）。
pub fn validate_skill_id(raw: &str) -> AppResult<String> {
    let id = raw.trim();
    if id.is_empty() || id.len() > 64 {
        return Err(AppError::Invalid(
            "skill_id 不能为空且长度不能超过 64 个字符".into(),
        ));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Invalid(
            "skill_id 仅允许使用英文字母、数字、连字符(-)和下划线(_)".into(),
        ));
    }
    Ok(id.to_string())
}

/// 校验并规范化附属资源相对路径（禁止绝对路径、`..`、根目录、隐藏路径）。
pub fn normalize_resource_rel_path(raw: &str) -> AppResult<PathBuf> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err(AppError::Invalid("resource_path 不能为空".into()));
    }
    let path = Path::new(&trimmed);
    if path.is_absolute() {
        return Err(AppError::Invalid(
            "resource_path 必须是相对路径，禁止绝对路径".into(),
        ));
    }
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.starts_with('.') {
                    return Err(AppError::Invalid(format!(
                        "不允许访问隐藏路径或非法段: `{s}`"
                    )));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::Invalid(
                    "resource_path 禁止包含 `..` 或越界路径成分".into(),
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(AppError::Invalid("resource_path 无效".into()));
    }
    Ok(clean)
}

fn ensure_within_dir(dir: &Path, target: &Path) -> AppResult<()> {
    let canon_dir = fs::canonicalize(dir).map_err(|e| io_err("校验 Skill 目录失败", e))?;
    let canon_target = fs::canonicalize(target).map_err(|e| io_err("校验附属文件路径失败", e))?;
    if !canon_target.starts_with(&canon_dir) {
        return Err(AppError::Invalid(
            "权限拒绝：目标文件超出当前 Skill 目录边界".into(),
        ));
    }
    Ok(())
}

fn rel_to_posix(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn collect_resource_files(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, cur: &Path, depth: usize, out: &mut Vec<String>) {
        if depth > 6 || out.len() >= MAX_RESOURCE_FILES {
            return;
        }
        let Ok(entries) = fs::read_dir(cur) else {
            return;
        };
        let mut items: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        items.sort();
        for p in items {
            if out.len() >= MAX_RESOURCE_FILES {
                break;
            }
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, depth + 1, out);
            } else if p.is_file() {
                let Ok(rel) = p.strip_prefix(root) else {
                    continue;
                };
                if rel == Path::new(SKILL_MAIN_FILE) {
                    continue;
                }
                if is_text_resource(&p) {
                    out.push(rel_to_posix(rel));
                }
            }
        }
    }

    let mut out = Vec::new();
    walk(dir, dir, 0, &mut out);
    out
}

fn is_text_resource(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "md" | "markdown" | "txt" | "json" | "yaml" | "yml" | "toml" | "xml" | "csv" | "prompt" | ""
    )
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    let prefix: String = s.chars().take(max_chars).collect();
    format!("{prefix}\n\n...（内容已截断，原文共 {total} 字符）")
}

/// 解析 `SKILL.md` 顶部轻量 YAML frontmatter。
pub fn parse_skill_markdown(raw: &str) -> ParsedSkillDoc {
    let normalized = raw.replace("\r\n", "\n");
    let mut doc = ParsedSkillDoc {
        enabled: true,
        always_on: false,
        ..Default::default()
    };
    let trimmed_start = normalized.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed_start
        .strip_prefix("---\n")
        .or_else(|| trimmed_start.strip_prefix("--- \n"))
    {
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            let after = &rest[end_idx + 4..];
            let body = after.strip_prefix('\n').unwrap_or(after).trim_start_matches('\n');
            for line in fm.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((k, v)) = line.split_once(':') else {
                    continue;
                };
                let key = k.trim().to_ascii_lowercase();
                let val = unquote_yaml_scalar(v.trim());
                match key.as_str() {
                    "name" => doc.name = Some(val),
                    "description" => doc.description = Some(val),
                    "enabled" => {
                        if let Some(b) = parse_bool(&val) {
                            doc.enabled = b;
                        }
                    }
                    "always_on" | "alwayson" | "always_apply" => {
                        if let Some(b) = parse_bool(&val) {
                            doc.always_on = b;
                        }
                    }
                    "tags" => {
                        doc.tags = parse_inline_list(&val);
                    }
                    _ => {}
                }
            }
            doc.body = body.to_string();
            return doc;
        }
    }
    doc.body = trimmed_start.to_string();
    doc
}

/// 生成标准 `SKILL.md`（带 YAML frontmatter + Markdown 正文）。
pub fn format_skill_markdown(
    name: &str,
    description: &str,
    enabled: bool,
    always_on: bool,
    tags: &[String],
    body: &str,
) -> String {
    let mut fm = Vec::new();
    fm.push("---".to_string());
    fm.push(format!("name: {}", quote_yaml_if_needed(name)));
    fm.push(format!("description: {}", quote_yaml_if_needed(description)));
    fm.push(format!("enabled: {enabled}"));
    if always_on {
        fm.push("always_on: true".to_string());
    }
    let clean_tags: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if !clean_tags.is_empty() {
        let joined = clean_tags
            .iter()
            .map(|t| quote_yaml_if_needed(t))
            .collect::<Vec<_>>()
            .join(", ");
        fm.push(format!("tags: [{joined}]"));
    }
    fm.push("---".to_string());
    let body_clean = body.replace("\r\n", "\n");
    if body_clean.trim().is_empty() {
        format!("{}\n", fm.join("\n"))
    } else {
        format!("{}\n\n{}\n", fm.join("\n"), body_clean.trim_matches('\n'))
    }
}

/// 从用户输入中解析显式 `/skill:<id>` 或 `/skill <id>` 触发指令。
/// 返回 `(匹配到的 skill_id 列表)`（去重保序）。
pub fn extract_explicit_skill_mentions(user_text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let chars: Vec<char> = user_text.chars().collect();
    let len = chars.len();
    let mut i = 0;
    while i < len {
        if chars[i] == '/' && (i == 0 || chars[i - 1].is_whitespace()) {
            let rest: String = chars[i..].iter().collect();
            let lower = rest.to_ascii_lowercase();
            let after_prefix = if lower.starts_with("/skill:") {
                Some(&rest[7..])
            } else if lower.starts_with("/skill ") || lower.starts_with("/skill\t") {
                Some(rest[6..].trim_start())
            } else {
                None
            };
            if let Some(tail) = after_prefix {
                let token: String = tail
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if !token.is_empty() && !found.iter().any(|x| x == &token) {
                    found.push(token);
                }
            }
        }
        i += 1;
    }
    found
}

fn infer_description_from_body(body: &str) -> String {
    for line in body.lines() {
        let t = line.trim().trim_start_matches('#').trim();
        if !t.is_empty() {
            return t.chars().take(120).collect();
        }
    }
    "本地自定义技能".to_string()
}

fn unquote_yaml_scalar(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        t.to_string()
    }
}

fn quote_yaml_if_needed(s: &str) -> String {
    let single_line = s.replace(['\r', '\n'], " ").trim().to_string();
    if single_line.is_empty()
        || single_line.contains(':')
        || single_line.contains('#')
        || single_line.contains('"')
        || single_line.starts_with('[')
        || single_line.starts_with('{')
    {
        let escaped = single_line.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        single_line
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn parse_inline_list(s: &str) -> Vec<String> {
    let trimmed = s.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .map(|item| unquote_yaml_scalar(item.trim()))
        .filter(|x| !x.is_empty())
        .collect()
}

pub const BUILTIN_MULTI_PANEL_COMIC_BODY: &str = r#"# 多格整页成人漫画分镜规范（4–6 格整页排布）

当用户需要绘制 **4–6 格多格整页漫画**（或显式指定多格分镜页）时，遵循以下专项规范，并与当前系统激活的气泡模式（NAI 生成气泡 / 后期手绘矢量气泡）及去 AI 味文案规范协同执行：

## 1. 分格像素预算与电影剪辑纪律
- 多格整页将画布切分成多块，**单个小格的绝对像素高度远低于单图**——因此小格严禁硬塞双人完整中远景 3/4 全身交合（必然触发脸崩或四肢糊成一团），而应顺应像素尺度律：
  - **小格**：专注**纯侧颜、情欲失神/阿黑颜脸部特写、插入结合部/体液拉丝局部特写或道具反应格**；
  - **主冲击大格**：承接需要高像素支撑的双人完整头身实战交合、高潮大动态与环境纵深。
- **电影级跨格剪辑语法**：
  - **正反打动作匹配（Match Cut）**：用同一只伸出的手或关键道具跨越两格无缝缝合视线与空间；
  - **同轴逐格推进特写**：2–3 格保持同一视角轴线由半身→面部→眼部递进逼近，无对白即可营造心跳压迫；
  - **荷兰角（`dutch_angle`）**：在惊变或秩序崩塌前夕倾斜构图制造生理不安；
  - **宏观冷酷外景反衬与空间地标回环**：情绪崩溃瞬间猛拉远景切至雨夜/建筑外景留白，或跨幕复用同一扇门/小路记录关系演变。

## 2. 4–6 格九方位统筹排布与细节特写格去噪
- 除用户明确指定格数外，整页设计 **4–6 格**（1 个主冲击成人大格 + 剧情推进格 + 至少 **1–2 个独立局部细节特写格**，如插入结合部、体液拉丝、小腹隆起、阿黑颜/失神微表情、手部揉捏或关键道具湿印），在全画布九方位（`top-left / top-center / top-right / middle-left / center / middle-right / bottom-left / bottom-center / bottom-right`）中灵活变换行列切分，不偷懒只画 1–2 格、不把小格全堆右侧一列、不连续多页复用同一套骨架或动作递进，也不让全页清一色中景站桩。
- **细节特写格去噪**：关键道具/痕迹（湿印、凌乱床单、手机屏幕、遗落衣物等）开 `Other` 槽写 `no humans, object focus, extreme close-up`；结合部/手足/部位局部特写用 `lower body only / pussy focus / penis focus / feet focus / hands focus / extreme close-up, cropped, no head, no face` 强锁镜头，绝不把未入画的头脸与全身衣物抄进该槽。
- 高张力悬疑或情绪爆发页可按需采用无对白默片留白（借 `thought bubble` 心理意象对比或空间化拟声词叙事）。

## 3. 默认「细白沟纯矩形网格」+ 推荐主格「人物破格/出格」
- 主体 `[[#漫画元件|...]]` 写 `comic, manga, comic page, 1.3::multiple views, split screen, panel layout, thin straight white gutters::`（按当前气泡模式决定是否加气泡词；未获用户明确要求时不写 `inset, drop_shadow, floating, overlay, background, full-bleed`）。
- 主体 `[[#画面剧情|...]]` **只写切格总句 + 每格一行极简方位骨架行**（主冲击格可加一句人物头肩/曲线/手臂自然跨过细白沟破格到邻格前景的描述），**绝不在主体写单格具体体位、表情或剧情**，也绝不出现 `panel 1 / border / frame / no frame` 等编号或实体相框词——每格具体演什么 100% 交给落在对应画布区域的角色槽具象差分 Tag。
- 特殊分镜手法（斜切/对角沟/L 形/锯齿/原生叠图浮窗）仅在用户明确要求时增量附加，不使用「升档」类黑话。

## 4. 多格漫画主体模板
```text
[[#画质画风|原样照搬生图室，禁增删]]§[[#画师串|原样照搬生图室，禁增删]]§[[#风格特效|原样照搬生图室，禁增删]]§[[#人物外貌|全页去重人数 + 单性别唯一时的完整外貌与穿脱状态]]§[[#环境场景|整页同一空间时写；各格不同则省略并下沉到各格槽位]]§[[#漫画元件|comic, manga, comic page, 1.3::multiple views, split screen, panel layout, thin straight white gutters::（按当前气泡模式增减气泡词）]]§[[#画面剧情|nsfw, explicit, The page is a cleanly divided [4-6]-panel rectangular comic grid tightly filling the entire canvas with thin straight white gutters and zero overlapping panels: [行列排布]. [可选主格人物破格句]
top-left: Separate rectangular comic panel in the upper-left cell.
...]]
```

## 5. 坏格高清修补（`ImageOverlay`）与卡片交付
- **坏格高清修补**：`ImageOverlay` 仅用于修补已生成多格漫画中因单格过小导致的远景坏脸/局部鬼图（先 `grid` 定位，单独出高清修补单图时省略全局 `uc` 并完整继承画师串、外貌发饰、光影与体位朝向，`border_width` 默认 `0`、最多 `1~2` 极细线）。
- **`WritePromptCard` 交付**：`mode` 填 `"multi_panel_comic"`，`layout_xml` 与切格骨架及角色槽坐标一致；建议先调 `WritePromptCard` 目视确认分镜格与角色圆点落点，再调 `NovelAI` 出图自检。
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn skill_store_crud_and_progressive_disclosure_security() {
        let dir = tempdir().unwrap();
        let store = SkillStore::new(dir.path().join("skills"));

        // 1. 新建技能并读取
        let saved = store
            .save_skill(&SaveSkillInput {
                id: "manga-pacing".into(),
                name: "漫画节奏编排".into(),
                description: "控制4-6格成人漫画的节奏与特写分配".into(),
                enabled: true,
                always_on: false,
                tags: vec!["comic".into(), "layout".into()],
                body: "# 节奏步骤\n1. 先定主冲击格".into(),
            })
            .unwrap();
        assert_eq!(saved.summary.id, "manga-pacing");
        assert_eq!(saved.summary.name, "漫画节奏编排");
        assert!(saved.summary.enabled);
        assert!(!saved.summary.always_on);
        assert_eq!(saved.summary.tags, vec!["comic", "layout"]);
        assert!(saved.body.contains("先定主冲击格"));

        // 2. 添加附属参考文档（Level 3 渐进式披露）
        let updated = store
            .save_resource(
                "manga-pacing",
                "references/closeup_examples.md",
                "## 特写示例\n- 极近局部特写",
            )
            .unwrap();
        assert_eq!(
            updated.summary.resource_files,
            vec!["references/closeup_examples.md"]
        );

        let res_text = store
            .read_resource("manga-pacing", "references/closeup_examples.md")
            .unwrap();
        assert!(res_text.contains("极近局部特写"));

        // 3. 路径穿越防护
        assert!(store.read_resource("manga-pacing", "../secret.txt").is_err());
        assert!(store.read_resource("manga-pacing", "/etc/passwd").is_err());
        assert!(store.read_resource("manga-pacing", ".hidden").is_err());
        assert!(store
            .save_resource("manga-pacing", "SKILL.md", "overwrite")
            .is_err());

        // 4. 列表扫描与删除
        let list = store.list_skills().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "manga-pacing");

        store
            .delete_resource("manga-pacing", "references/closeup_examples.md")
            .unwrap();
        assert!(store
            .get_skill("manga-pacing")
            .unwrap()
            .summary
            .resource_files
            .is_empty());

        store.delete_skill("manga-pacing").unwrap();
        assert!(store.list_skills().unwrap().is_empty());
    }

    #[test]
    fn extracts_explicit_skill_mentions() {
        assert_eq!(
            extract_explicit_skill_mentions("请用 /skill:manga-pacing 和 /skill pose_guide 帮我画"),
            vec!["manga-pacing", "pose_guide"]
        );
        assert!(extract_explicit_skill_mentions("普通对话 https://example.com/skill:abc").is_empty());
    }

    #[test]
    fn seeds_builtin_multi_panel_comic_skill_without_overwriting_user_edits() {
        let dir = tempdir().unwrap();
        let store = SkillStore::new(dir.path().join("skills"));
        store.ensure_builtin_skills().unwrap();

        let seeded = store.get_skill(BUILTIN_MULTI_PANEL_COMIC_SKILL_ID).unwrap();
        assert_eq!(seeded.summary.name, "多格整页漫画分镜");
        assert!(seeded.summary.enabled);
        assert!(!seeded.summary.always_on);
        assert!(seeded.body.contains("4–6 格"));

        // 用户修改后再次调用 ensure_builtin_skills 不应覆盖
        store
            .save_skill(&SaveSkillInput {
                id: BUILTIN_MULTI_PANEL_COMIC_SKILL_ID.into(),
                name: "我的自定义多格规范".into(),
                description: "自定义".into(),
                enabled: true,
                always_on: false,
                tags: vec!["comic".into()],
                body: "# 自定义正文".into(),
            })
            .unwrap();
        store.ensure_builtin_skills().unwrap();
        let after = store.get_skill(BUILTIN_MULTI_PANEL_COMIC_SKILL_ID).unwrap();
        assert_eq!(after.summary.name, "我的自定义多格规范");
        assert!(after.body.contains("自定义正文"));
    }
}
