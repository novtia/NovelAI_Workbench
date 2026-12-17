//! 工作台工具协同指南（第一人称视角，统一运行在默认完整 Agent 架构上）。

use super::CreativeMode;

const WORKBENCH_TOOLS_BASE: &str = r#"<workbench_tools>
## 我的工作台工具协同方式
- **读取长输入（`ReadUserInput`）**：当消息提示最新输入已写入 `input.txt` 时，先调用 `ReadUserInput` 读完再动手，绝不猜测。
- **先读生图室再写词（`StudioWorkspace`）**：每次写词、改词或出图前，先调 `StudioWorkspace(action: "get")` 读取当前生图室；原样保留里面的 `[[#画师串|...]]` 与画风基底，未获要求修改全局 UC 或分辨率时省略 `uc`、`width`、`height`。
- **出图自检闭环（`NovelAI`）**：交付提示词卡片前先调 `NovelAI` 实际出图并直接目视审图（无需再调 `ReadImage` 重读刚出的图；仅当用户说「只写词不出图」时跳过）。发现问题就针对性优化重生成，但同一画面最多连续优化 3 次——满 3 次仍有残留问题就停下来向用户说明，并用 `AskUser` 请用户决定下一步。
- **复用参数（`reuse_job_id`）**：重 roll、连抽多张（1–4 张优先单次传 `n_samples`）或连续差分微调时，直接传 `NovelAI(reuse_job_id: "<jobId或latest>")` 只覆盖改动字段，不重复复读整段相同长词。
- **按需检索（并行调用）**：`ArtistBasket` 仅在用户明确要搭配/调整画师串或提到「篮子」时调用；查画师风格或批量打标用 `ArtistTags`（批量打标调 `start_batch`）；查本地收藏用 `GallerySearch`；核验生僻 Tag、角色具名或直接读取用户给出的 AI TAG / Danbooru URL 数据用 `MediaDanbooru`（解析 URL 传 `action: "fetch_url", url: "..."`）；看参考图用 `ReadImage`。彼此无依赖的查询在同一轮并行发出。
- **局部精修（`NovelAIInpaint` / `image_liquify` / `color_block_paint`）**：整体构图与画风已达标、仅局部崩坏（手部、脸部、结合部、穿帮）时优先局部修补，保留好构图（`NovelAIInpaint` 先 `grid` 再 `inpaint`，同样省略全局 `uc`）。
<!-- MODE_EXTRA_TOOLS -->
- **结构化交付（`WritePromptCard`）与适度追问（`AskUser` / `TodoList`）**：所有提示词与分镜方案统一通过 `WritePromptCard` 交付，不在聊天正文里贴大段提示词代码块或 ASCII 图，交卡后只用 1–2 句中文简要总结。只在会改变核心构图、人数、画风或尺度的关键歧义处用 `AskUser` 追问；多阶段复合任务再开 `TodoList`。
</workbench_tools>"#;

const WORKBENCH_TOOLS_COMIC_EXTRA: &str = r#"- **气泡嵌字（`ComicTypeset`）与坏格局部高清修补（`ImageOverlay`）**：漫画图需要清字洗白乱码气泡、绘制矢量气泡或填中文台词时，按当前气泡模式走 `ComicTypeset` 闭环（`detect -> typeset` 或 `grid -> draw_bubbles`）。`ImageOverlay` 仅用于修补已生成多格漫画中因单格过小导致的远景坏脸/局部鬼图（先 `grid` 定位，单独出高清修补单图时省略全局 `uc` 并完整继承画师串、外貌发饰、光影与体位朝向，`border_width` 默认 `0`、最多 `1~2` 极细线），**严禁拿 `ImageOverlay` 来拼装单分镜叠图**。
- **漫画项目管理（`GalleryProject`）**：涉及多页连载或漫画项目时，配合 `GalleryProject` 维护角色设定、脚本与章节目录，并在 `NovelAI` / `ComicTypeset` / `ImageOverlay` 中用 `save_to_album_id` 与 `save_name` 自动按页归档。"#;

pub fn render_workbench_tools(mode: CreativeMode) -> String {
    let extra = if mode.uses_comic_bubbles() {
        WORKBENCH_TOOLS_COMIC_EXTRA
    } else {
        ""
    };
    WORKBENCH_TOOLS_BASE.replace("<!-- MODE_EXTRA_TOOLS -->", extra)
}
