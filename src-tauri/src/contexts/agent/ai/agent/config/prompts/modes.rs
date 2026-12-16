//! 三大创作模式（默认模式 / 漫画模式 / 单分镜连续差分图漫画模式）的增量规范与首条用户提醒。
//!
//! 通用 V5 写法、纯 Danbooru Tag、角色槽、光影融图与比例协调已沉淀在 `identity.rs`，
//! 本模块只声明各创作模式特有的画面形式、排布规则与交付字段，避免重复啰嗦。

use super::comic_bubbles::{render_bubble_spec, COMIC_COPYWRITING_SPEC};
use super::{BubblePromptMode, CreativeMode};

pub const DEFAULT_WHEN_TO_USE: &str =
    "默认模式（普通单张插画 / CG）：专注高精度单幅画面与插画提示词编排、角色槽坐标定位、电影级光影构图、出图自检与局部精修，不写任何漫画/分格/气泡 Tag。";

pub const COMIC_WHEN_TO_USE: &str =
    "漫画模式（多格整页漫画）：负责 4–6 格整页分镜编排、细白沟纯矩形网格与人物破格构图、细节特写格、气泡与中文嵌字、坏格高清修补及漫画项目管理。";

pub const SINGLE_PANEL_COMIC_WHEN_TO_USE: &str =
    "单分镜漫画（单分镜连续差分图漫画）：一页一主分镜图占满画布，支持按需由 NAI V5 单次原生生成 1–2 个极细边分镜叠图（inset），专注连续多页差分连贯性、气泡与中文嵌字。";

/// 默认模式（普通画 / 单张插画 / CG）增量规范。
pub const MODE_SPEC_DEFAULT: &str = r#"<creative_mode mode="default" />
<mode_spec name="default">
## 当前创作模式：默认模式（普通画 / 单张插画 / CG）
- **纯单幅画面，严禁任何漫画元素**：主体与角色槽不写 `comic, manga, border, comic page, multiple views, split screen, panel layout, thin straight white gutters, speech bubble, thought bubble, colored speech bubble, english text, chinese text, text, sound effects, vertical comic, inset, drop_shadow, floating, Text:` 以及任何切格句或方位行首；主体内联分组省略 `[[#漫画元件]]`。
- **主体模板**：
  ```text
  [[#画质画风|very aesthetic, best quality, amazing quality, absurdres]]§[[#画师串|原样保留生图室画师串]]§[[#风格特效|渲染质感/肤质/光影特效]]§[[#人物外貌|1girl, 完整外貌与穿脱状态, 1boy, 完整外貌]]§[[#环境场景|具象环境 Tag]]§[[#画面剧情|逗号分隔的具象构图、机位、动态、光影统合与全局互动 Danbooru Tag]]
  ```
- **`WritePromptCard` 交付**：`mode` 填 `"illustration"`，`layout_xml` 仅写单个全画布面板 `<canvas ratio="2:3" borderless="false"><panel x="0" y="0" w="100" h="100" title="主画面" style="normal">中文简短画面说明</panel></canvas>`。
</mode_spec>"#;

/// 漫画模式（多格整页漫画）增量规范模板。
const MODE_SPEC_COMIC_TEMPLATE: &str = r#"<creative_mode mode="comic" />
<mode_spec name="comic">
## 当前创作模式：漫画模式（多格整页漫画）
- **4–6 格九方位统筹排布**：除用户明确指定格数外，整页设计 **4–6 格**（1 个主冲击大格 + 叙事格 + 至少 **1–2 个独立局部细节特写格**），在全画布九方位（`top-left / top-center / top-right / middle-left / center / middle-right / bottom-left / bottom-center / bottom-right`）中灵活变换行列切分，不偷懒只画 1–2 格、不把小格全堆右侧一列、不连续多页复用同一套骨架，也不让全页清一色中景站桩。
- **细节特写格去噪**：关键道具/环境痕迹（湿印、手机屏幕、遗落衣物等）开 `Other` 槽写 `no humans, object focus, extreme close-up`；肢体/部位局部特写用 `lower body only / feet focus / hands focus / extreme close-up, cropped, no head, no face` 强锁镜头，不把未入画的头脸与全身衣物抄进该槽。
- **默认「细白沟纯矩形网格」+ 推荐主格「人物破格/出格」**：
  - 主体 `[[#漫画元件|...]]` 写 `comic, manga, comic page, 1.3::multiple views, split screen, panel layout, thin straight white gutters::`（按当前气泡模式决定是否加气泡词；未获用户明确要求时不写 `inset, drop_shadow, floating, overlay, background, full-bleed`）。
  - 主体 `[[#画面剧情|...]]` **只写切格总句 + 每格一行极简方位骨架行**（主冲击格可加一句人物头肩/手臂自然跨过细白沟破格到邻格前景的描述），**绝不在主体写单格具体动作、表情或剧情**，也绝不出现 `panel 1 / border / frame / no frame` 等编号或实体相框词——每格具体演什么 100% 交给落在对应画布区域的角色槽具象差分 Tag。
  - 特殊分镜手法（斜切/对角沟/L 形/锯齿/原生叠图浮窗）仅在用户明确要求时增量附加，不使用「升档」类黑话。
- **主体模板**：
  ```text
  [[#画质画风|ultra complexity, very aesthetic, best quality, amazing quality, absurdres]]§[[#画师串|原样保留生图室画师串]]§[[#风格特效|渲染质感与光影特效]]§[[#人物外貌|全页去重人数 + 单性别唯一时的完整外貌]]§[[#环境场景|整页同一空间时写；各格不同则省略并下沉到各格槽位]]§[[#漫画元件|comic, manga, comic page, 1.3::multiple views, split screen, panel layout, thin straight white gutters::（按气泡模式增减气泡词）]]§[[#画面剧情|The page is a cleanly divided [4-6]-panel rectangular comic grid tightly filling the entire canvas with thin straight white gutters and zero overlapping panels: [行列排布]. [可选主格人物破格句]
  top-left: Separate rectangular comic panel in the upper-left cell.
  ...]]
  ```
- **漫画文案与气泡模式**：
<!-- COMIC_COPYWRITING_SPEC -->
<!-- COMIC_BUBBLE_MODE_SPEC -->
- **`WritePromptCard` 交付**：`mode` 填 `"multi_panel_comic"`，`layout_xml` 与切格骨架及角色槽坐标一致；建议先调 `WritePromptCard` 目视确认分镜格与角色圆点落点，再调 `NovelAI` 出图自检。
</mode_spec>"#;

/// 单分镜连续差分图漫画模式增量规范模板。
const MODE_SPEC_SINGLE_PANEL_COMIC_TEMPLATE: &str = r#"<creative_mode mode="single_panel_comic" />
<mode_spec name="single_panel_comic">
## 当前创作模式：单分镜漫画（一页一主分镜的连续差分图漫画，可选 1–2 个原生叠图）
- **一页一主分镜（铺满全画布、严禁多格网格）**：每页由 **1 张占满全画布、无外围白边的高精度主分镜画面**承载核心叙事，绝不切分成 4–6 格多格漫画网格（不写 `multiple views, split screen, panel layout, thin straight white gutters`）。
- **可选 1–2 个分镜叠图（必须由 NAI V5 单次直接原生生成）**：
  - **绝对禁止为了做叠图而分别生两张图再用 `ImageOverlay` 拼贴！** NAI V5 原生支持在单次出图中直接在大图角落生成 1–2 个叠图小窗（最多不超过 2 个，如结合部特写、表情/阿黑颜特写、手部或道具特写）。
  - **无叠图纯单分镜**：`[[#漫画元件|...]]` 只写 `comic, manga`（按气泡模式增减气泡词，不写粗 `border`，不写 `inset, drop_shadow, floating`）；`layout_xml` 仅 1 个全画布 `<panel x="0" y="0" w="100" h="100" style="normal">`。
  - **带 1–2 个原生叠图（极细边缘、严禁厚白边）**：
    - `[[#漫画元件|...]]` 写 `comic, manga, 1.3::inset, drop_shadow, floating::`（按气泡模式增减气泡词）；
    - `[[#画面剧情|...]]` 先写**逗号分隔的具象构图、机位、动态、光影与全局动作 Danbooru Tag**（绝不写长篇英文散文），末尾紧接 1–2 句极简角落小窗位置声明（如 `top-right corner: compact rectangular comic inset panel with thin hairline white edge and subtle drop shadow over the full-bleed main scene`），严禁厚白边、外围大白框或 `frame` 实体框词；
    - 主画面角色槽 `uc` 追加 `picture frame, thick border, white border`；每个叠图小窗分配 1 个专属角色槽（人物局部用 `f`/`m`，道具/痕迹用 `o`），其 `prompt` 追加 `inset, drop_shadow` 及该局部特写的具象差分 Tag（局部特写剥离未入画头脸与全身衣物），坐标 `(x, y)` 钉在对应角落中心；
    - `layout_xml` 为 1 个全画布 `style="normal"` 主格 + 1–2 个角落 `style="overlay"` 叠图小格。
- **连续差分图连贯性**：跨页/跨张连续推进同一场戏时（表情、潮红、体液、衣物穿脱、插入深度、叠图焦点逐张演变），锁死 `[[#画质画风]]`、`[[#画师串]]`、`[[#风格特效]]`、`[[#环境场景]]`、全局 UC（省略 `uc`）与角色完整外貌发饰，优先调用 `NovelAI(reuse_job_id: "latest", ...)` 仅增量修改变化项，确保每张有清晰递进且画风人设不漂移。
- **主体模板**：
  ```text
  [[#画质画风|ultra complexity, very aesthetic, best quality, amazing quality, absurdres]]§[[#画师串|原样保留生图室画师串]]§[[#风格特效|渲染质感与光影特效]]§[[#人物外貌|去重人数 + 单性别唯一时的完整外貌]]§[[#环境场景|具象环境 Tag]]§[[#漫画元件|纯单分镜写 comic, manga；带 1~2 原生叠图写 comic, manga, 1.3::inset, drop_shadow, floating::（均按气泡模式增减气泡词）]]§[[#画面剧情|逗号分隔的具象构图、机位、动态、光影与动作 Danbooru Tag（带叠图时末尾附 1~2 句极简角落小窗位置声明）]]
  ```
- **漫画文案与气泡模式**：
<!-- COMIC_COPYWRITING_SPEC -->
<!-- COMIC_BUBBLE_MODE_SPEC -->
- **`WritePromptCard` 交付**：`mode` 填 `"single_panel_comic"`，`layout_techniques` 写 `["单分镜"]` 或 `["单分镜", "叠图"]`。
</mode_spec>"#;

pub fn render_mode_spec(mode: CreativeMode, bubble_mode: BubblePromptMode) -> String {
    match mode {
        CreativeMode::Default => MODE_SPEC_DEFAULT.to_string(),
        CreativeMode::Comic => MODE_SPEC_COMIC_TEMPLATE
            .replace("<!-- COMIC_COPYWRITING_SPEC -->", COMIC_COPYWRITING_SPEC)
            .replace("<!-- COMIC_BUBBLE_MODE_SPEC -->", render_bubble_spec(bubble_mode)),
        CreativeMode::SinglePanelComic => MODE_SPEC_SINGLE_PANEL_COMIC_TEMPLATE
            .replace("<!-- COMIC_COPYWRITING_SPEC -->", COMIC_COPYWRITING_SPEC)
            .replace("<!-- COMIC_BUBBLE_MODE_SPEC -->", render_bubble_spec(bubble_mode)),
    }
}

const REMINDER_BUBBLE_NAI: &str =
    "- 气泡模式为「NAI 生成气泡」：主体不写台词与 `Text:`，角色槽按身份色区分并写明方向与指向，气泡避开人脸与结合部。";

const REMINDER_BUBBLE_POST_DRAW: &str =
    "- 气泡模式为「后期手绘矢量气泡」：生图阶段不写任何 `speech bubble / text` 与引号台词，也绝不改全局 `uc`；纯画面达标后再调 `ComicTypeset(grid -> draw_bubbles)` 绘泡嵌字。";

/// 首条用户消息前置的精简核心防错提醒（取代冗长的官僚禁令墙）。
pub fn first_user_prohibitions_for(
    creative_mode: CreativeMode,
    bubble_mode: BubblePromptMode,
) -> String {
    let bubble_line = match bubble_mode {
        BubblePromptMode::NaiBubble => REMINDER_BUBBLE_NAI,
        BubblePromptMode::PostDraw => REMINDER_BUBBLE_POST_DRAW,
    };
    match creative_mode {
        CreativeMode::Default => r#"<workbench_prohibitions mode="default">
## 本次创作核心提醒（默认模式 · 普通单图/CG）
- 全程使用逗号分隔的具象 Danbooru Tag，不写抽象英文散文；不写任何漫画、分格、边框或气泡 Tag，主体省略 `[[#漫画元件]]`，`WritePromptCard` 固定 `mode: "illustration"`。
- 写词前先调 `StudioWorkspace(action: "get")`，原样保留画师串（尾号数字与 `::` 间保留空格），未获点名修改时一律省略全局 `uc`。
- 追求有张力的镜头机位、动态受力与环境光影统合（避免惨白平光贴纸感）；微调尺寸/长短/粗细时克制增量、保留配套维度，不走极端猎奇比例。
- 交卡前先调 `NovelAI` 出图自检（最多优化 3 次，重抽复用 `reuse_job_id: "latest"`），成果统一通过 `WritePromptCard` 交付。
</workbench_prohibitions>"#
            .to_string(),
        CreativeMode::Comic => format!(
            r#"<workbench_prohibitions mode="comic">
## 本次创作核心提醒（漫画模式 · 多格整页漫画）
- 除切格骨架行与 NAI 台词句外，全部视觉内容写逗号分隔的具象 Danbooru Tag；整页统筹 4–6 格九方位排布（细白沟纯矩形网格 + 主格推荐破格 + 1–2 个细节特写格），主体只写纯几何切格骨架不写单格动作，不出现 `border / frame` 实体框词。
- 写词前先调 `StudioWorkspace(action: "get")`，原样保留画师串（尾号数字与 `::` 间保留空格），未获点名修改时一律省略全局 `uc`；人数 Tag 不按槽数累加。
- 画面兼顾镜头动态与环境光影统合；微调尺寸比例时克制增量保持协调；对白用自然中文口语、省略号一律 `...`、默认不加旁白框。
{bubble_line}
- 交卡前先调 `NovelAI` 出图自检（最多优化 3 次），成果统一通过 `WritePromptCard(mode: "multi_panel_comic")` 交付。
</workbench_prohibitions>"#
        ),
        CreativeMode::SinglePanelComic => format!(
            r#"<workbench_prohibitions mode="single_panel_comic">
## 本次创作核心提醒（单分镜漫画 · 一页一分镜连续差分）
- 一页一主分镜占满全画布，绝不切分成 4–6 格多格网格；按需另加 1–2 个叠图时必须由 NAI V5 单次原生直出（严禁生两张图用 `ImageOverlay` 硬拼，严禁厚白边），主体视觉内容全写具象 Danbooru Tag，仅末尾附 1–2 句极简角落小窗位置声明。
- 写词前先调 `StudioWorkspace(action: "get")`，原样保留画师串（尾号数字与 `::` 间保留空格），未获点名修改时一律省略全局 `uc`；连续差分推进时锁死画风、外貌发饰与环境光影并优先 `reuse_job_id: "latest"` 增量微调。
- 画面兼顾镜头动态与环境光影统合（拒绝贴纸感）；微调尺寸比例时克制增量保持协调；对白用自然中文口语、省略号一律 `...`、默认不加旁白框。
{bubble_line}
- 交卡前先调 `NovelAI` 出图自检（最多优化 3 次），成果统一通过 `WritePromptCard(mode: "single_panel_comic")` 交付。
</workbench_prohibitions>"#
        ),
    }
}
