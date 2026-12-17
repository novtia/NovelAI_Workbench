//! 漫画文案去 AI 味规范、气泡生成模式（NAI 气泡 / 后期手绘矢量气泡）与 `ComicTypeset` 嵌字闭环。

use super::BubblePromptMode;

/// 漫画对白、旁白、内心独白与拟声词的通用去 AI 味文案规范。
pub const COMIC_COPYWRITING_SPEC: &str = r#"- **漫画文案风格（说人话、去 AI 味、不复读画面）**：
  1. **自然中文口语，拒绝小说腔与日漫倒装腔**：对白是角色当场脱口而出的通顺中文（单泡通常 4–14 字，不塞长句文字墙），成人戏直白自然、服务情欲互动/挑逗/嘴硬反差/羞辱压迫或高潮失控；用正常中文动宾语序（写「别扯我头发！」「把手拿开！」「好烫，射进来了...」，不写「头发、别扯…」「手、拿开…」）；不用顿号 `、` 当结巴停顿（改用逗号、换行或 `...`）；杜绝 AI 网文腔与端架子伪古风（如「雾冷山阶」「眸光微动」「空气仿佛凝固」「宛如/仿佛/不禁/半分」「一股接一股」），古风/冷峻题材也只微调称谓与克制语序。
  2. **旁白（`narration`）极度克制，默认不加**：只在交代画面本身看不出的时间/地点跳转或必要前情时写极短一句（≤ 8 字），绝不把第三人称动作、神态或景物描写做成旁白。
  3. **内心独白（`monologue`）必须是第一人称瞬间闪念**（如 `麻烦...`、`不行...别看...`），不写成第三人称播报。
  4. **看图不复读，善用默片留白**：画面已经通过表情、肢体、构图或道具交代清楚的信息，不用台词再解说一遍；氛围格、特写格、潜入悬疑或极端情绪崩溃页可以直接采用**无对白默片留白**（必要时用纯图形思考泡 `thought bubble` 传达心理对比），避免无谓台词稀释电影沉浸感。
  5. **区分音效与人声，让「声音视觉化」**：环境/动作音效不塞进带尾巴的对话气泡；情绪爆发或失控时优先用短促真实的人声喘息与叫喊（如 `唔...`、`哈啊...`、`呃啊...`，搭配 `shout` / `flash`）；在无对白或强空间张力场景中，可将拟声词/喘息/心形音效当作**具备空间轨迹的视觉道具**（如从微开门缝飘入冷色房间的声符、从雨夜木屋冲向夜空的巨大声浪、从暖光敞开门内涌出对比门外冷雨的喘息符号），以声画空间对位替代说明式对白。
  6. **省略号格式**：所有省略号一律写三个英文句点 `...`，不用单字符 `…` 或 `……`；用户已给出具体台词原文时原样尊重。 "#;

pub const TYPESET_WORKFLOW_NAI: &str = r#"- **后期中文嵌字闭环（`ComicTypeset` · NAI 气泡模式）**：
  - NAI 生成的气泡出现乱码或需要替换为清晰中文台词时，先调 `ComicTypeset(action: "detect", blob_hash: ...)` 查看带 `#1/#2/...` 编号的标注图；
  - 再调 `ComicTypeset(action: "typeset", items: [{ bubble_id, text, ... }])` 一键洗白并自适应填入中文台词；
  - 直接目视审看返回的成品图，检查断行、清晰度与文案自然度。"#;

pub const TYPESET_WORKFLOW_POST_DRAW: &str = r#"- **后期直接绘制气泡并嵌字闭环（`ComicTypeset` · 后期手绘气泡模式）**：
  - 纯画面达标后，凡剧情需要中文对白、独白或必要旁白：
    1. 先调 `ComicTypeset(action: "grid", blob_hash: ...)` 获取叠加 `0.1~0.9` 归一化坐标网格的辅助图；
    2. 观察网格，避开人脸、私处、交合结合部、乳房与关键视觉主体，选定每个气泡中心 `(x, y)` 与说话人方向 `(tail_x, tail_y)`；
    3. 调 `ComicTypeset(action: "draw_bubbles", blob_hash: ..., bubbles: [...])` 一次性绘制矢量气泡并填字（支持 `style: "speech" | "shout" | "flash" | "monologue" | "narration"`，情绪爆发/高潮优先 `shout` / `flash`，内心独白用柔雾 `monologue`，用不同 `border_color` / `fill_color` 区分角色身份色；**省略 `width` / `height` / `font_size`** 交由系统全页统一字号紧凑排版）；
    4. 直接审看返回成品图，若有遮挡或文案生硬，微调后重新对原纯画面调用 `draw_bubbles`。"#;

pub const BUBBLE_SPEC_NAI: &str = r#"
- **漫画/文字元件（当前模式：NAI 生成气泡）**：漫画默认在 `[[#漫画元件|...]]` 写 `comic, manga, colored speech bubble, english text, text, speech bubble`（无对白时去掉文字气泡词；中文对白用 `chinese text`；按需加 `thought bubble`、`sound effects`、`vertical comic`）。
- **文字句式（角色框内唯一允许的自然语言，原文 3–16 词）**：
  - 旁白（无框黑字）：`There's a line of black text to the [left/right/above/below] of the [girl/boy] that says "原文"`
  - 对话框（含形状+边色+底色+字色+落点+指向）：`There's a [形状] [边色]-bordered speech bubble with a [底色] fill and [字色] text to the [left/right] of the [boy/girl], pointing at the [boy/girl], that says "原文."`
  - 思考泡：`There's a [形状] [颜色] thought cloud with [字色] text to the [left/right] of the [girl/boy], pointing at the [girl/boy], that says "原文?"`
  - 气泡避开人脸、私处与结合部；主体不写台词或 `Text:`；不同角色区分专属身份色并跨页复用（例如女主 `round` + `crimson-bordered` + `white` 底；反派/压迫方 `jagged` + `dirty-yellow` + `dark yellow` 底；玩家主角 `square` + `amber-bordered` + `pale-gray` 底），有人说话时主体加 `colored speech bubble`。
- **后期中文嵌字**：NAI 气泡乱码或需换中文时，走 `ComicTypeset(detect -> typeset)` 闭环。"#;

pub const BUBBLE_SPEC_POST_DRAW: &str = r#"
- **漫画/文字元件（当前模式：后期直接绘气泡嵌字，生图不出气泡）**：
  - 生图阶段主体 `[[#漫画元件|...]]` 与所有角色槽**不写** `speech bubble`、`thought bubble`、`colored speech bubble`、`english text`、`chinese text`、`text`、`sound effects` 或任何引号台词/`Text:`；仅保留纯画面漫画元件。
  - **绝不为了去气泡而改全局 `uc`**（继续省略 `uc` 锁死画风）；如需抑制意外文字气泡，仅在角色槽 `characters[].uc` 中按需补充，并在构图里自然留出放气泡的空间。
- **后期手绘矢量气泡闭环**：纯画面达标后，走 `ComicTypeset(grid -> draw_bubbles)` 闭环，省略 `width / height / font_size`，气泡避开人脸、私处与结合部。"#;

pub fn bubble_mode_key(mode: BubblePromptMode) -> &'static str {
    match mode {
        BubblePromptMode::NaiBubble => "nai_bubble",
        BubblePromptMode::PostDraw => "post_draw",
    }
}

pub fn render_bubble_spec(mode: BubblePromptMode) -> &'static str {
    match mode {
        BubblePromptMode::NaiBubble => BUBBLE_SPEC_NAI,
        BubblePromptMode::PostDraw => BUBBLE_SPEC_POST_DRAW,
    }
}
