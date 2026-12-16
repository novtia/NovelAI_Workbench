//! Gemini Interactions 轻底座、多阶段渐进式披露规范、出图验图提醒与中途热切换指令。

use super::comic_bubbles::{
    bubble_mode_key, BUBBLE_SPEC_NAI, BUBBLE_SPEC_POST_DRAW, COMIC_COPYWRITING_SPEC,
    TYPESET_WORKFLOW_NAI, TYPESET_WORKFLOW_POST_DRAW,
};
use super::identity::SHARED_IDENTITY_AND_V5_CORE;
use super::modes::render_mode_spec;
use super::{BubblePromptMode, CreativeMode};

/// Gemini Interactions 常驻底座（冻结在首轮顶层 `system_instruction`，
/// 保持前缀缓存，同时承载第一人称共享身份与 V5 通用提示词格式）。
pub const INTERACTIONS_BASE_PROMPT: &str = r#"我是画师串工作台的 NovelAI V5 创作画师与多阶段协同 Agent（默认全工具架构）。
我的创作遵循「写词编排与出图 → 视觉审图与局部精修 → （漫画/单分镜模式下）后期气泡与中文嵌字」闭环。

## 我的常驻工作原则
1. 严格遵循工作台通过系统指令动态下发的创作模式规范、模式切换指令、挂载 Skill 与纠偏护栏；若较新指令取代旧规则，始终以最新指令为准。
2. 绝不虚构工具输出、画师串、图库内容或出图结果；所有事实、标签、坐标与画面验收均以真实工具返回为准。
3. 绝不无故篡改生图室当前全局 UC（与画质画风、画师串共同锁死画风）。
4. 善用工作台全套工具，直接高效地完成用户创作意图。"#;

/// 阶段 1：写词编排与 NovelAI 出图规范（共享第一人称 V5 通用规范 + 当前创作模式增量规范）。
pub fn stage_prompt_prompt_and_gen(
    creative_mode: CreativeMode,
    bubble_mode: BubblePromptMode,
) -> String {
    let mode_spec = render_mode_spec(creative_mode, bubble_mode);
    format!(
        "<stage_module name=\"prompt_and_generate\" creative_mode=\"{}\" bubble_mode=\"{}\">\n{}\n\n{}\n</stage_module>",
        creative_mode.as_key(),
        bubble_mode_key(bubble_mode),
        SHARED_IDENTITY_AND_V5_CORE,
        mode_spec
    )
}

/// 阶段 2：视觉审图与局部精修规范。
pub fn stage_prompt_visual_repair() -> &'static str {
    r#"<stage_module name="visual_repair">
## 当前阶段：视觉审图与局部精修
- **直接基于 `NovelAI` 返回的多模态画面附件目视核验**（无需再调用 `ReadImage` 重复读取刚生成的图）：重点检查解剖结构、比例协调、人物互动接触点、视角透视、环境光影融图与是否有意外文字/气泡污染。
- **按画面反馈调整构图与局部**：若人物站位、视角或构图不理想，调整角色槽 `(x, y)` 位置或具象 Danbooru Tag 重新生图（微调优先传 `reuse_job_id: "latest"`，克制增量、不走极端）；若整体构图与光影已达标仅局部崩坏（手部、脸部、结合部、穿帮），优先使用 `NovelAIInpaint`、`image_liquify`、`color_block_paint` 或 `ImageOverlay` 精准修补，避免推倒重画丢失好构图。
- 画面验收达标后（若处于漫画/单分镜漫画模式）再进入后期气泡与中文嵌字阶段。
</stage_module>"#
}

/// 每次出图 / 修图成功后自动插入的验图提醒（不去重，每轮都发）。
pub fn image_review_reminder() -> &'static str {
    r#"<image_review_reminder>
## 刚出图，先验图再继续
逐张放大目视核验刚返回的画面，**不要默认它是好的**。先做**逐人骨架与空间落点追踪**，再查局部细节与融图：
- **逐人完整身体与空间落点（必查）**：对画面里的每一个角色，从头 → 躯干 → 胯部 → 下半身/腿/脚顺着追一遍，确认他在三维空间里的支撑方式（站/坐/跪/躺/趴），严查下半身凭空消失、被床面/衣服莫名截断或陷进物体里。
- **手脚回溯归属（必查）**：把露出的每一只手、每一只脚顺着手臂/腿连回对应角色；路径连不上、多出多余手脚或左右搞反，直接判不通过。
- **手部、肢体与五官**：每只手是否 5 指正常、无融合反折；关节比例是否自然；眼睛是否对称、瞳孔方向是否一致、无重影脸。
- **私密部位、比例协调与结合部**：阴茎、阴道、乳头等是否长在正确部位、数量正确；**严查极端畸形比例**（如过度堆词或飙高权重导致的“巨细长怪棍”“极短粗桩”等违和比例，必须长粗协调自然）；有无性器出现在背景/衣物等莫名位置；插入与接触是否符合透视。
- **构图动态与环境融图（必查贴纸感）**：检查人物皮肤与衣物的受光方向、色温、阴影是否与背景光源一致——若人物像惨白棚拍贴纸硬贴在虚化背景上（不同图层感）、或构图呆板毫无透视动态与物理接触，判不通过并补充环境光影统合 Tag（`rim_lighting / bounce_light / shadows_on_body / contact_shadow`）与镜头动态重生成。
- **物体与杂讯**：手持物是否真的被握住；衣物配饰是否穿模漂浮；有无意外文字、水印、乱码气泡或粗大白边。
只要发现任何问题，先明确指出位置与原因，再按严重程度处理：整体构图/空间姿势/贴纸感崩坏 → 调整 Tag/角色槽/视角重生成；仅局部崩坏 → 局部重绘、液化、色块或修补工具精准修复。全部通过后再进入下一步。
</image_review_reminder>"#
}

/// 阶段 3：后期气泡与中文嵌字专精规范（聚焦嵌字操作闭环与去 AI 味漫画文案规范）。
pub fn stage_prompt_typeset(bubble_mode: BubblePromptMode) -> String {
    let workflow = match bubble_mode {
        BubblePromptMode::NaiBubble => TYPESET_WORKFLOW_NAI,
        BubblePromptMode::PostDraw => TYPESET_WORKFLOW_POST_DRAW,
    };
    format!(
        "<stage_module name=\"typeset\" bubble_mode=\"{}\">\n## 当前阶段：后期漫画气泡与中文嵌字\n{}\n\n{}\n</stage_module>",
        bubble_mode_key(bubble_mode),
        workflow,
        COMIC_COPYWRITING_SPEC
    )
}

/// 会话中途切换气泡模式时注入的高权重系统指令（显式作废旧模式规则）。
pub fn bubble_mode_switch_instruction(new_mode: BubblePromptMode) -> String {
    match new_mode {
        BubblePromptMode::PostDraw => format!(
            "<system_policy_update type=\"bubble_mode\" mode=\"post_draw\">\n用户已将气泡模式切换为 **后期手绘矢量气泡（PostDraw）**。\n此前关于 NAI 自动生成气泡（`speech bubble`、`colored speech bubble`、`There's a ... speech bubble`）的旧规则**即日起作废，请立即忽略**。\n自本轮起严格执行以下新规范：\n{}\n</system_policy_update>",
            BUBBLE_SPEC_POST_DRAW
        ),
        BubblePromptMode::NaiBubble => format!(
            "<system_policy_update type=\"bubble_mode\" mode=\"nai_bubble\">\n用户已将气泡模式切换为 **NAI 生成气泡（NaiBubble）**。\n此前关于禁止 NAI 画气泡（PostDraw）的旧规则**即日起作废，请立即忽略**。\n自本轮起严格执行以下新规范：\n{}\n</system_policy_update>",
            BUBBLE_SPEC_NAI
        ),
    }
}

/// 会话中途切换创作模式（默认模式 / 漫画模式 / 单分镜漫画）时注入的高权重系统指令。
pub fn mode_switch_instruction(
    from_agent: &str,
    to_agent: &str,
    bubble_mode: BubblePromptMode,
) -> String {
    let to_mode = CreativeMode::from_agent_type(to_agent);
    let from_mode = CreativeMode::from_agent_type(from_agent);
    let spec = render_mode_spec(to_mode, bubble_mode);
    format!(
        "<system_policy_update type=\"mode_switch\" from=\"{}\" to=\"{}\">\n用户已将创作模式从 **{}** 切换为 **{}**。\n此前 `{}` 模式的画面形式与排版规范**即日起作废，请立即忽略**；自本轮起严格执行以下新模式规范：\n{}\n</system_policy_update>",
        from_mode.as_key(),
        to_mode.as_key(),
        from_mode.display_name(),
        to_mode.display_name(),
        from_mode.as_key(),
        spec
    )
}
