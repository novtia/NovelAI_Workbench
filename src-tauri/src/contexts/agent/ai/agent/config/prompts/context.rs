//! 绑定漫画项目 `<bound_project>`、项目规则 `<project_rules>` 与本地 Skills `<available_skills>` 上下文渲染。

/// 当前会话绑定的漫画项目上下文摘要（用于注入系统提示词）。
#[derive(Debug, Clone)]
pub struct BoundProjectPromptInfo {
    pub project_id: String,
    pub name: String,
    pub description: String,
    pub reading_direction: String,
    pub tree_summary: String,
}

/// 将 `GalleryService::get_album_tree(Some(project_id))` 返回的目录树格式化为紧凑文本，
/// 便于模型快速获知当前项目的目录结构、`album_id` 与文档 `doc_id`。
pub fn format_project_tree_summary(tree: &serde_json::Value) -> String {
    fn walk(node: &serde_json::Value, depth: usize, out: &mut Vec<String>, max_lines: usize) {
        if out.len() >= max_lines {
            return;
        }
        let indent = "  ".repeat(depth);
        let id = node["id"].as_str().unwrap_or("");
        let name = node["name"].as_str().unwrap_or("未命名");
        let img_cnt = node["imageCount"].as_i64().unwrap_or(0);
        let doc_cnt = node["docCount"].as_i64().unwrap_or(0);
        out.push(format!(
            "{indent}- {name} (album_id: `{id}`, 图片: {img_cnt}, 文档: {doc_cnt})"
        ));
        if let Some(docs) = node["docs"].as_array() {
            for d in docs {
                if out.len() >= max_lines {
                    break;
                }
                let did = d["id"].as_str().unwrap_or("");
                let dname = d["name"].as_str().unwrap_or("文档");
                let dtype = d["docType"].as_str().unwrap_or("note");
                out.push(format!(
                    "{indent}  - [文档:{dtype}] {dname} (doc_id: `{did}`)"
                ));
            }
        }
        if let Some(children) = node["children"].as_array() {
            for child in children {
                if out.len() >= max_lines {
                    break;
                }
                walk(child, depth + 1, out, max_lines);
            }
        }
    }

    let mut lines = Vec::new();
    walk(tree, 0, &mut lines, 80);
    if lines.len() >= 80 {
        lines.push(
            "  - ...（目录较多，可调用 `GalleryProject(action: \"get_tree\")` 查看完整子树）"
                .to_string(),
        );
    }
    lines.join("\n")
}

/// 组装注入系统提示词末尾的 `<bound_project>` 漫画项目提示词块。
pub fn render_bound_project_prompt(info: &BoundProjectPromptInfo) -> String {
    let dir_label = match info.reading_direction.as_str() {
        "ltr" => "从左到右 (ltr)",
        "webtoon" => "条漫纵向连读 (webtoon)",
        _ => "日漫从右到左 (rtl)",
    };
    let desc_line = if info.description.trim().is_empty() {
        String::new()
    } else {
        format!("- **项目简介**：{}\n", info.description.trim())
    };
    let tree_block = if info.tree_summary.trim().is_empty() {
        "- （目录树暂无内容，可调用 `GalleryProject(action: \"get_tree\")` 查询）".to_string()
    } else {
        info.tree_summary.clone()
    };

    format!(
        r#"
<bound_project>
# 当前绑定漫画项目上下文与工具范围约束

当前对话已在输入框锁定至指定漫画项目，本次会话中的所有漫画创作、文档读写与成图归档必须围绕该项目展开：
- **项目名称**：{name}
- **项目 ID (`project_id`)**：`{project_id}`
- **阅读方向**：{dir_label}
{desc_line}
## 当前项目目录树与文档索引
{tree_block}

## 项目范围强制限制（工具层已生效）
1. **`GalleryProject` 严格锁定在当前项目内**：
   - `get_tree`、`create_folder`、`rename_folder`、`move_folder`、`delete_folder`、`list_docs`、`read_doc`、`write_doc`、`delete_doc`、`archive_image`、`move_artwork`、`rename_artwork`、`reorder_artworks` 仅允许操作本项目（`{project_id}`）及其子目录内的资源，访问或修改项目外任何目录/文档/作品将被拒绝。
   - **禁止**调用 `create_project` 新建其他项目；**禁止**删除或移出项目根目录 `{project_id}` 本身。
2. **生图与后期归档限制**：
   - 调用 `NovelAI`、`NovelAIInpaint`、`ComicTypeset`、`ImageOverlay` 时，若传入 `save_to_album_id` 进行自动归档，目标目录**必须属于本项目（`{project_id}`）或其子目录**，否则调用会被前置拒绝。
3. **只读参考放行**：
   - `GallerySearch` 与 `ReadImage` 仍可跨图库只读检索与参考其他收藏夹、参考图或单画师测试集。
4. **创作连贯性建议**：
   - 开始绘制新页面或撰写新分镜前，优先通过 `GalleryProject(action: "read_doc")` 查阅本项目「角色设定」「脚本分镜」中的已有文档，保持角色外貌、画师串、台词身份色与剧情连贯；成图与嵌字完成后优先归档至本项目对应章节目录。
</bound_project>"#,
        name = info.name,
        project_id = info.project_id,
        dir_label = dir_label,
        desc_line = desc_line,
        tree_block = tree_block,
    )
}

/// 系统提示词中的单个按需加载 Skill 清单项（Level 1 渐进式披露）。
#[derive(Debug, Clone)]
pub struct SkillPromptEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub resource_count: usize,
}

/// 组装注入系统提示词的本地渐进式披露 Skills 区块：
/// - `on_demand`：仅输出轻量清单（id + name + description），由模型按需调用 `ReadSkill` 加载；
/// - `always_on`：标记为 `always_on: true` 的启用技能直接内联正文。
pub fn render_available_skills_prompt(
    on_demand: &[SkillPromptEntry],
    always_on: &[(String, String, String)],
) -> String {
    if on_demand.is_empty() && always_on.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if !on_demand.is_empty() {
        out.push_str("\n<available_skills>\n");
        out.push_str("# 可用本地技能（渐进式披露按需加载）\n\n");
        out.push_str("当用户任务与以下某个技能高度相关，或用户使用 `/skill:<id>` 指定技能时，请先调用 `ReadSkill(skill_id: \"<id>\")` 读取其完整 `SKILL.md` 指南与可用附属文件列表；仅在确实需要查阅某份附属参考文档时，再调用 `ReadSkill(skill_id: \"<id>\", resource_path: \"...\")` 按需加载：\n");
        for s in on_demand {
            let extra = if s.resource_count > 0 {
                format!("（含 {} 份可按需读取的附属参考文件）", s.resource_count)
            } else {
                String::new()
            };
            out.push_str(&format!(
                "- `{}` — **{}**：{}{}\n",
                s.id, s.name, s.description, extra
            ));
        }
        out.push_str("</available_skills>");
    }
    if !always_on.is_empty() {
        out.push_str("\n<always_on_skills>\n");
        out.push_str("# 始终生效技能指南\n");
        for (id, name, body) in always_on {
            out.push_str(&format!("\n## {name} (`{id}`)\n{}\n", body.trim()));
        }
        out.push_str("</always_on_skills>");
    }
    out
}

/// 解析项目规则文档（`docType == "rule"`）顶部的轻量 YAML frontmatter：
/// - 若包含 `enabled: false`（不区分大小写），返回 `(false, body)`；
/// - 否则默认返回 `(true, body)`（自动剥离 frontmatter 头）。
pub fn parse_rule_doc_frontmatter(raw: &str) -> (bool, String) {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed_start = normalized.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed_start
        .strip_prefix("---\n")
        .or_else(|| trimmed_start.strip_prefix("--- \n"))
    {
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            let after = &rest[end_idx + 4..];
            let body = after
                .strip_prefix('\n')
                .unwrap_or(after)
                .trim_start_matches('\n')
                .to_string();
            let mut enabled = true;
            for line in fm.lines() {
                let line = line.trim();
                if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("enabled") {
                        let val = v.trim().trim_matches('"').trim_matches('\'');
                        if matches!(
                            val.to_ascii_lowercase().as_str(),
                            "false" | "no" | "off" | "0"
                        ) {
                            enabled = false;
                        }
                    }
                }
            }
            return (enabled, body);
        }
    }
    (true, trimmed_start.to_string())
}

/// 绑定项目的单条已启用项目规则。
#[derive(Debug, Clone)]
pub struct ProjectRulePromptItem {
    pub doc_id: String,
    pub name: String,
    pub folder_path: String,
    pub body: String,
}

/// 组装注入系统提示词的 `<project_rules>` 区块。
pub fn render_project_rules_prompt(project_id: &str, rules: &[ProjectRulePromptItem]) -> String {
    let mut out = String::new();
    out.push_str("\n<project_rules>\n");
    out.push_str("# 当前漫画项目规则（最高优先级遵守）\n\n");
    if rules.is_empty() {
        out.push_str(&format!(
            "当前项目（`{project_id}`）暂无已启用的项目规则文档。若用户在对话中要求「记住一条项目规则」或新增/修改/停用项目规则，可直接调用 `GalleryProject(action: \"write_doc\", album_id: \"{project_id}\", doc_type: \"rule\", name: \"...\", content: \"...\")` 在本项目内维护（停用某条规则可在文档开头写入 `---\\nenabled: false\\n---`）。\n"
        ));
    } else {
        out.push_str("以下规则来自当前漫画项目中所有已启用的「项目规则（`docType: rule`）」文档，创作提示词、分镜、台词与归档时**必须严格遵守**；当用户要求新增、修改或停用项目规则时，可调用 `GalleryProject(action: \"write_doc\", doc_type: \"rule\", ...)` 更新对应文档（停用时在正文开头写入 `---\\nenabled: false\\n---`）：\n");
        for r in rules {
            let loc = if r.folder_path.trim().is_empty() {
                "项目根目录".to_string()
            } else {
                r.folder_path.clone()
            };
            out.push_str(&format!(
                "\n## {} (doc_id: `{}`, 位置: {})\n{}\n",
                r.name,
                r.doc_id,
                loc,
                r.body.trim()
            ));
        }
    }
    out.push_str("</project_rules>");
    out
}
