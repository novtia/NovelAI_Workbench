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
}
