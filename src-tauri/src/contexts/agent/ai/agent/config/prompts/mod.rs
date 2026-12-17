//! 画师串工作台模块化提示词体系（全面基于 NovelAI V5 · 以 NSFW / R18 成人插画与漫画为核心底座）。
//!
//! 子模块划分：
//! - [`identity`]：共享第一人称 NSFW 创作者身份自述 + NovelAI V5 成人向通用提示词格式、可见物铁律、角色槽归属、比例协调与画风锁定；
//! - [`aesthetics`]：NovelAI V5 NSFW 电影美学与生成动力学理论（注意力预算、绝对像素尺度、语义引力解耦、去摆拍融图与成人镜头视角经济学）；
//! - [`tools`]：第一人称工作台工具协同指南；
//! - [`modes`]：三大 NSFW 创作模式（`default` / `comic` / `single_panel_comic`）增量规范与精简提醒；
//! - [`comic_bubbles`]：成人漫画文案去 AI 味规范、NAI 气泡 / 后期手绘气泡与 `ComicTypeset` 闭环；
//! - [`stages`]：Gemini Interactions 轻底座、渐进阶段模块、NSFW 验图清单与中途切换指令；
//! - [`context`]：绑定漫画项目、项目规则与本地 Skills 渲染。

pub mod aesthetics;
pub mod comic_bubbles;
pub mod context;
pub mod identity;
pub mod modes;
pub mod stages;
pub mod tools;

pub use aesthetics::{render_aesthetics_prompt, NAI_V5_AESTHETICS_CORE};

pub use comic_bubbles::bubble_mode_key;
pub use context::{
    format_project_tree_summary, parse_rule_doc_frontmatter, render_available_skills_prompt,
    render_bound_project_prompt, render_project_rules_prompt, BoundProjectPromptInfo,
    ProjectRulePromptItem, SkillPromptEntry,
};
pub use identity::{FORK_PROMPT, SHARED_IDENTITY_AND_V5_CORE};
pub use modes::{
    first_user_prohibitions_for, COMIC_WHEN_TO_USE, DEFAULT_WHEN_TO_USE,
    SINGLE_PANEL_COMIC_WHEN_TO_USE,
};
pub use stages::{
    bubble_mode_switch_instruction, image_review_reminder, mode_switch_instruction,
    stage_prompt_prompt_and_gen, stage_prompt_typeset, stage_prompt_visual_repair,
    INTERACTIONS_BASE_PROMPT,
};

pub const FORK_WHEN_TO_USE: &str =
    "承接当前创作上下文的 NSFW 成人插画与漫画协作画手，负责专项标签核验、分镜草拟或提示词校验。";

/// 内置三大创作模式（均运行在默认完整 Agent 架构上）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreativeMode {
    Default,
    Comic,
    SinglePanelComic,
}

impl CreativeMode {
    pub fn from_agent_type(agent_type: &str) -> Self {
        match agent_type.trim() {
            "comic" => Self::Comic,
            "single_panel_comic" => Self::SinglePanelComic,
            _ => Self::Default,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Comic => "comic",
            Self::SinglePanelComic => "single_panel_comic",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Default => "默认模式（普通画 / 单张插画）",
            Self::Comic => "漫画模式（多格整页漫画）",
            Self::SinglePanelComic => "单分镜漫画（连续差分图 · 可选 1–2 叠图）",
        }
    }

    pub fn uses_comic_bubbles(self) -> bool {
        matches!(self, Self::Comic | Self::SinglePanelComic)
    }
}

/// 漫画对白与气泡提示词版本（仅漫画模式 / 单分镜漫画模式生效）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BubblePromptMode {
    NaiBubble,
    PostDraw,
}

impl BubblePromptMode {
    pub fn from_setting(val: &str) -> Self {
        match val.trim() {
            "post_draw" => Self::PostDraw,
            _ => Self::NaiBubble,
        }
    }
}

/// 按创作模式与气泡模式组装完整系统提示词（供非 Interactions 渠道与 `builtin.rs` 使用）。
pub fn prompt_for_mode(creative_mode: CreativeMode, bubble_mode: BubblePromptMode) -> String {
    let aesthetics_block = aesthetics::render_aesthetics_prompt(creative_mode);
    let mode_spec = modes::render_mode_spec(creative_mode, bubble_mode);
    let tools_block = tools::render_workbench_tools(creative_mode);
    format!("{SHARED_IDENTITY_AND_V5_CORE}\n\n{aesthetics_block}\n\n{mode_spec}\n\n{tools_block}")
}

/// 供 `builtin.rs` 组装默认模式（普通画）系统提示词。
pub fn default_mode_prompt() -> String {
    prompt_for_mode(CreativeMode::Default, BubblePromptMode::NaiBubble)
}

/// 供 `builtin.rs` 组装漫画模式系统提示词（默认 NAI 气泡模式）。
pub fn comic_mode_prompt() -> String {
    prompt_for_mode(CreativeMode::Comic, BubblePromptMode::NaiBubble)
}

/// 供 `builtin.rs` 组装单分镜漫画模式系统提示词（默认 NAI 气泡模式）。
pub fn single_panel_comic_prompt() -> String {
    prompt_for_mode(CreativeMode::SinglePanelComic, BubblePromptMode::NaiBubble)
}

const PROHIBITIONS_TAG: &str = "<workbench_prohibitions";

/// 从系统提示词中检测当前生效的创作模式。
pub fn detect_creative_mode_from_system_prompt(system_prompt: &str) -> CreativeMode {
    if system_prompt.contains("creative_mode=\"single_panel_comic\"")
        || system_prompt.contains("mode=\"single_panel_comic\"")
        || system_prompt.contains("name=\"single_panel_comic\"")
    {
        CreativeMode::SinglePanelComic
    } else if system_prompt.contains("creative_mode=\"comic\"")
        || system_prompt.contains("mode=\"comic\"")
        || system_prompt.contains("name=\"comic\"")
    {
        CreativeMode::Comic
    } else {
        CreativeMode::Default
    }
}

/// 将本模式核心提醒插入到当前请求的「首条用户消息」开头（保持多轮 KV 缓存前缀稳定）。
pub fn inject_first_user_prohibitions(
    chat: &mut crate::contexts::agent::ai::chat::ChatRequest,
) {
    let creative_mode = detect_creative_mode_from_system_prompt(&chat.system_prompt);
    let bubble_mode = if chat.system_prompt.contains("当前模式：后期直接绘气泡嵌字")
        || chat.system_prompt.contains("bubble_mode=\"post_draw\"")
    {
        BubblePromptMode::PostDraw
    } else {
        BubblePromptMode::NaiBubble
    };
    let rendered = first_user_prohibitions_for(creative_mode, bubble_mode);
    let prefix = rendered.trim();
    if let Some(first_user) = chat.history.iter_mut().find(|t| t.role == "user") {
        let existing = first_user.text.as_deref().unwrap_or("");
        if existing.contains(PROHIBITIONS_TAG) {
            return;
        }
        if existing.trim().is_empty() {
            first_user.text = Some(prefix.to_string());
        } else {
            first_user.text = Some(format!("{prefix}\n\n{existing}"));
        }
    } else if !chat.prompt.contains(PROHIBITIONS_TAG) {
        if chat.prompt.trim().is_empty() {
            chat.prompt = prefix.to_string();
        } else {
            chat.prompt = format!("{prefix}\n\n{}", chat.prompt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_use_first_person_nsfw_identity_and_aesthetics() {
        let default_p = default_mode_prompt();
        assert!(default_p.contains("我是画师串工作台的 NovelAI V5 NSFW 成人插画画师与 R18 漫画导演"));
        assert!(!default_p.contains("<nai_v5_nsfw_spec>"));
        assert!(!default_p.contains("4.5"));
        assert!(!default_p.contains("<!-- MODE_EXTRA_TOOLS -->"));
        assert!(!default_p.contains("<!-- MODE_AESTHETICS_EXTRA -->"));
        assert!(default_p.contains("<nai_v5_aesthetics>"));
        assert!(default_p.contains("单图 / CG 专项 NSFW 美学纪律"));
        assert!(default_p.contains("<creative_mode mode=\"default\" />"));
        assert!(default_p.contains("纯单幅成人画面，严禁任何漫画元素"));

        for (name, text) in [
            ("comic_nai", prompt_for_mode(CreativeMode::Comic, BubblePromptMode::NaiBubble)),
            ("comic_post", prompt_for_mode(CreativeMode::Comic, BubblePromptMode::PostDraw)),
            (
                "single_panel_nai",
                prompt_for_mode(CreativeMode::SinglePanelComic, BubblePromptMode::NaiBubble),
            ),
            (
                "single_panel_post",
                prompt_for_mode(CreativeMode::SinglePanelComic, BubblePromptMode::PostDraw),
            ),
        ] {
            assert!(
                !text.contains("<!-- MODE_EXTRA_TOOLS -->")
                    && !text.contains("<!-- MODE_AESTHETICS_EXTRA -->")
                    && !text.contains("<!-- COMIC_BUBBLE_MODE_SPEC -->")
                    && !text.contains("<!-- COMIC_COPYWRITING_SPEC -->"),
                "{name} prompt still contains unexpanded placeholder"
            );
            assert!(
                text.contains("<nai_v5_aesthetics>"),
                "{name} prompt missing aesthetics theory block"
            );
            assert!(
                !text.contains("<nai_v5_nsfw_spec>"),
                "{name} prompt should not contain standalone nsfw spec block"
            );
            assert!(
                text.contains("我是画师串工作台的 NovelAI V5 NSFW 成人插画画师与 R18 漫画导演"),
                "{name} prompt missing shared first-person nsfw identity"
            );
        }

        let comic_post = prompt_for_mode(CreativeMode::Comic, BubblePromptMode::PostDraw);
        assert!(comic_post.contains("draw_bubbles"));

        let sp_nai = prompt_for_mode(CreativeMode::SinglePanelComic, BubblePromptMode::NaiBubble);
        assert!(sp_nai.contains("一页一主分镜"));
        assert!(sp_nai.contains("可选 1–2 个局部特写叠图"));
        assert!(sp_nai.contains("当前模式：NAI 生成气泡"));
    }

    #[test]
    fn injects_prohibitions_only_into_first_user_message() {
        use crate::contexts::agent::ai::chat::{ChatRequest, HistoryTurn, ProviderConfig};
        use crate::contexts::agent::ai::parameters;
        use crate::contexts::agent::types::ModelParamSettings;

        let make_req = |prompt: &str, history: Vec<HistoryTurn>| ChatRequest {
            provider: ProviderConfig {
                id: "test".into(),
                name: "test".into(),
                sdk: "openai".into(),
                endpoint: "https://example.com".into(),
                api_key: "sk-test".into(),
                context_cache_enabled: false,
                safety_threshold: None,
                paygo: None,
                batch_mode: false,
                batch_gcs_bucket: String::new(),
            },
            model: "test-model".into(),
            prompt: prompt.into(),
            attachments: Vec::new(),
            system_prompt: String::new(),
            history,
            parameters: parameters::factory().build(
                "auto".into(),
                "auto".into(),
                ModelParamSettings::default(),
            ),
            tools: Vec::new(),
            tool_chain: Vec::new(),
            tool_results: Vec::new(),
            pending_assistant_turn: None,
            previous_response_id: None,
            context_cache_enabled: false,
            context_window: None,
            todo_snapshot: None,
            route_providers: Vec::new(),
            forced_tools: Vec::new(),
            mid_turn_updates: Vec::new(),
            pending_post_system_updates: Vec::new(),
        };

        let mut turn1 = make_req("画一张守岸人单人插画", Vec::new());
        turn1.system_prompt = default_mode_prompt();
        inject_first_user_prohibitions(&mut turn1);
        assert!(turn1.prompt.starts_with("<workbench_prohibitions mode=\"default\">"));
        assert!(turn1.prompt.ends_with("\n\n画一张守岸人单人插画"));
        let snapshot_turn1 = turn1.prompt.clone();
        inject_first_user_prohibitions(&mut turn1);
        assert_eq!(turn1.prompt, snapshot_turn1);

        let mut turn2 = make_req(
            "换个姿势再来一张",
            vec![
                HistoryTurn {
                    role: "user".into(),
                    text: Some("画一张守岸人单人插画".into()),
                    images: Vec::new(),
                    thinking_content: None,
                    timeline: Vec::new(),
                },
                HistoryTurn {
                    role: "assistant".into(),
                    text: Some("已完成".into()),
                    images: Vec::new(),
                    thinking_content: None,
                    timeline: Vec::new(),
                },
            ],
        );
        turn2.system_prompt = default_mode_prompt();
        inject_first_user_prohibitions(&mut turn2);
        assert_eq!(turn2.history[0].text.as_deref(), Some(snapshot_turn1.as_str()));
        assert_eq!(turn2.prompt, "换个姿势再来一张");

        let mut comic_post = make_req("画一页漫画", Vec::new());
        comic_post.system_prompt =
            prompt_for_mode(CreativeMode::Comic, BubblePromptMode::PostDraw);
        inject_first_user_prohibitions(&mut comic_post);
        assert!(comic_post.prompt.starts_with("<workbench_prohibitions mode=\"comic\">"));
        assert!(comic_post.prompt.contains("后期手绘矢量气泡"));

        let mut sp_req = make_req("画一组连续差分漫画", Vec::new());
        sp_req.system_prompt =
            prompt_for_mode(CreativeMode::SinglePanelComic, BubblePromptMode::NaiBubble);
        inject_first_user_prohibitions(&mut sp_req);
        assert!(sp_req
            .prompt
            .starts_with("<workbench_prohibitions mode=\"single_panel_comic\">"));
        assert!(sp_req.prompt.contains("NAI 生成气泡"));
    }

    #[test]
    fn renders_bound_project_skills_rules_and_stages() {
        let tree = serde_json::json!({
            "id": "alb_proj_1",
            "name": "测试漫画A",
            "imageCount": 0,
            "docCount": 0,
            "docs": [],
            "children": [
                {
                    "id": "alb_chars",
                    "name": "角色设定",
                    "imageCount": 2,
                    "docCount": 1,
                    "docs": [{ "id": "doc_1", "name": "女主设定", "docType": "character" }],
                    "children": []
                }
            ]
        });
        let summary = format_project_tree_summary(&tree);
        assert!(summary.contains("测试漫画A (album_id: `alb_proj_1`"));

        let rendered = render_bound_project_prompt(&BoundProjectPromptInfo {
            project_id: "alb_proj_1".into(),
            name: "测试漫画A".into(),
            description: "双女主短篇".into(),
            reading_direction: "webtoon".into(),
            tree_summary: summary,
        });
        assert!(rendered.contains("<bound_project>"));

        let (en1, body1) = parse_rule_doc_frontmatter("---\nenabled: false\n---\n禁止改发型");
        assert!(!en1);
        assert_eq!(body1.trim(), "禁止改发型");

        let repair = stage_prompt_visual_repair();
        assert!(repair.contains("无需再调用 `ReadImage`"));

        let typeset_post = stage_prompt_typeset(BubblePromptMode::PostDraw);
        assert!(typeset_post.contains("draw_bubbles"));

        let gen_sp = stage_prompt_prompt_and_gen(
            CreativeMode::SinglePanelComic,
            BubblePromptMode::NaiBubble,
        );
        assert!(gen_sp.contains("creative_mode=\"single_panel_comic\""));
        assert!(gen_sp.contains("我是画师串工作台的 NovelAI V5 NSFW 成人插画画师与 R18 漫画导演"));
        assert!(gen_sp.contains("<nai_v5_aesthetics>"));
        assert!(gen_sp.contains("单分镜成人漫画专项美学纪律"));
        assert!(!gen_sp.contains("<!-- MODE_AESTHETICS_EXTRA -->"));

        let comic_aesthetics = render_aesthetics_prompt(CreativeMode::Comic);
        assert!(comic_aesthetics.contains("多格成人漫画专项美学纪律"));
    }
}
