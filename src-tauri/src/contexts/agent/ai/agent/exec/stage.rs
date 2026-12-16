//! Deterministic creative stage controller for Gemini Interactions sessions.
//!
//! Tracks the current creative phase (`Discovery` → `PromptAndGenerate` →
//! `VisualRepair` → `Typeset`) and emits deduplicated `MidTurnSystemUpdate`
//! payloads (`system_input` + optional `removed_tools`) at phase transitions
//! without invalidating prompt prefix caching.

use std::collections::HashSet;

use crate::contexts::agent::ai::agent::config::prompts::{
    image_review_reminder, stage_prompt_prompt_and_gen, stage_prompt_typeset,
    stage_prompt_visual_repair, BubblePromptMode, CreativeMode,
};

/// 产出新画面的工具：成功执行后每轮都插入验图提醒。
const IMAGE_PRODUCING_TOOLS: &[&str] = &[
    "NovelAI",
    "NovelAIInpaint",
    "ImageOverlay",
    "image_liquify",
    "color_block_paint",
];
use crate::contexts::agent::ai::chat::{MidTurnSystemUpdate, MidTurnUpdateReason, ToolDefinition};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CreativeStage {
    Discovery,
    PromptAndGenerate,
    VisualRepair,
    Typeset,
}

#[derive(Debug)]
pub struct StageController {
    active: CreativeStage,
    loaded_stages: HashSet<CreativeStage>,
    creative_mode: CreativeMode,
    bubble_mode: BubblePromptMode,
    available_tool_names: HashSet<String>,
}

impl StageController {
    pub fn new(
        initial_stage: CreativeStage,
        creative_mode: CreativeMode,
        bubble_mode: BubblePromptMode,
        tools: &[ToolDefinition],
    ) -> Self {
        let mut loaded = HashSet::new();
        loaded.insert(initial_stage);
        Self {
            active: initial_stage,
            loaded_stages: loaded,
            creative_mode,
            bubble_mode,
            available_tool_names: tools.iter().map(|t| t.name.clone()).collect(),
        }
    }

    pub fn active_stage(&self) -> CreativeStage {
        self.active
    }

    /// Observe tools executed in the just-completed round and emit a stage
    /// transition `MidTurnSystemUpdate` if a new phase has been entered.
    /// Whenever an image-producing tool succeeded this round, an image review
    /// reminder is appended (or emitted on its own when no transition fires).
    pub fn observe_round(
        &mut self,
        executed_tools: &[(&str, bool)], // (tool_name, is_error)
    ) -> Option<MidTurnSystemUpdate> {
        let produced_image = executed_tools
            .iter()
            .any(|&(name, is_error)| !is_error && IMAGE_PRODUCING_TOOLS.contains(&name));
        let stage_update = self.observe_stage(executed_tools);
        if !produced_image {
            return stage_update;
        }
        match stage_update {
            Some(mut upd) => {
                upd.text.push_str("\n\n");
                upd.text.push_str(image_review_reminder());
                Some(upd)
            }
            None => Some(MidTurnSystemUpdate {
                text: image_review_reminder().to_string(),
                added_tools: Vec::new(),
                removed_tool_names: Vec::new(),
                reason: MidTurnUpdateReason::ImageReview,
            }),
        }
    }

    fn observe_stage(
        &mut self,
        executed_tools: &[(&str, bool)],
    ) -> Option<MidTurnSystemUpdate> {
        let mut target: Option<CreativeStage> = None;

        for &(name, is_error) in executed_tools {
            if is_error {
                continue;
            }
            match name {
                "ComicTypeset" => {
                    target = Some(CreativeStage::Typeset);
                }
                "NovelAI" => {
                    if target != Some(CreativeStage::Typeset) {
                        target = Some(CreativeStage::VisualRepair);
                    }
                }
                "NovelAIInpaint" | "ImageOverlay" | "image_liquify" | "color_block_paint" => {
                    if target != Some(CreativeStage::Typeset) {
                        target = Some(CreativeStage::VisualRepair);
                    }
                }
                "WritePromptCard" | "StudioWorkspace" => {
                    if self.active == CreativeStage::Discovery && target.is_none() {
                        target = Some(CreativeStage::PromptAndGenerate);
                    }
                }
                _ => {}
            }
        }

        let next = target?;
        if next == self.active || self.loaded_stages.contains(&next) {
            self.active = next;
            return None;
        }

        self.active = next;
        self.loaded_stages.insert(next);

        match next {
            CreativeStage::Discovery => None,
            CreativeStage::PromptAndGenerate => Some(MidTurnSystemUpdate {
                text: stage_prompt_prompt_and_gen(self.creative_mode, self.bubble_mode),
                added_tools: Vec::new(),
                removed_tool_names: Vec::new(),
                reason: MidTurnUpdateReason::StageTransition,
            }),
            CreativeStage::VisualRepair => Some(MidTurnSystemUpdate {
                text: stage_prompt_visual_repair().to_string(),
                added_tools: Vec::new(),
                removed_tool_names: Vec::new(),
                reason: MidTurnUpdateReason::StageTransition,
            }),
            CreativeStage::Typeset => {
                // During final typesetting, drop noisy discovery tools if present.
                let candidates = ["MediaDanbooru", "ArtistTags", "ArtistBasket"];
                let removed: Vec<String> = candidates
                    .iter()
                    .filter(|n| self.available_tool_names.contains(**n))
                    .map(|n| (*n).to_string())
                    .collect();
                Some(MidTurnSystemUpdate {
                    text: stage_prompt_typeset(self.bubble_mode),
                    added_tools: Vec::new(),
                    removed_tool_names: removed,
                    reason: MidTurnUpdateReason::StageTransition,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dummy_tools(names: &[&str]) -> Vec<ToolDefinition> {
        names
            .iter()
            .map(|n| ToolDefinition {
                name: (*n).into(),
                description: String::new(),
                schema: json!({ "type": "object" }),
            })
            .collect()
    }

    #[test]
    fn transitions_once_per_stage_and_prunes_discovery_tools_on_typeset() {
        let tools = dummy_tools(&["NovelAI", "ComicTypeset", "MediaDanbooru", "ArtistTags"]);
        let mut sc = StageController::new(
            CreativeStage::Discovery,
            CreativeMode::Comic,
            BubblePromptMode::PostDraw,
            &tools,
        );

        let u1 = sc
            .observe_round(&[("WritePromptCard", false)])
            .expect("should enter PromptAndGenerate");
        assert_eq!(u1.reason, MidTurnUpdateReason::StageTransition);
        assert!(u1.text.contains("prompt_and_generate"));

        // Repeating should not re-emit.
        assert!(sc.observe_round(&[("WritePromptCard", false)]).is_none());

        let u2 = sc
            .observe_round(&[("NovelAI", false)])
            .expect("should enter VisualRepair");
        assert!(u2.text.contains("visual_repair"));
        assert!(u2.text.contains("image_review_reminder"));

        // Every further generation re-injects the review reminder.
        let r1 = sc
            .observe_round(&[("NovelAI", false)])
            .expect("should remind after every generation");
        assert_eq!(r1.reason, MidTurnUpdateReason::ImageReview);
        assert!(r1.text.contains("5 根手指"));
        assert!(sc.observe_round(&[("NovelAIInpaint", false)]).is_some());
        // Failed generations do not trigger it.
        assert!(sc.observe_round(&[("NovelAI", true)]).is_none());

        let u3 = sc
            .observe_round(&[("ComicTypeset", false)])
            .expect("should enter Typeset");
        assert!(u3.text.contains("typeset"));
        assert!(u3.removed_tool_names.contains(&"MediaDanbooru".to_string()));
        assert!(u3.removed_tool_names.contains(&"ArtistTags".to_string()));
    }
}
