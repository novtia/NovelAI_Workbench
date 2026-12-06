//! Dynamic anti-drift guardrail monitor for long multi-turn creative loops.
//!
//! Only activated on Gemini Interactions channels (`supports_mid_turn_system_input`).
//! Inspects each completed tool round for common failure modes (global UC
//! mutation in PostDraw mode, overlapping character coordinates, typesetting
//! without grid / hardcoded bubble sizes, repeated tool errors or blind
//! re-generations) and emits a high-authority `MidTurnSystemUpdate` guardrail
//! with per-rule cooldown so it never spams.

use std::collections::HashMap;

use serde_json::Value;

use crate::contexts::agent::ai::chat::{MidTurnSystemUpdate, MidTurnUpdateReason};

const COOLDOWN_ROUNDS: u32 = 3;

#[derive(Debug, Default)]
pub struct GuardrailMonitor {
    round: u32,
    post_draw_mode: bool,
    seen_comic_grid: bool,
    consecutive_nai_without_review: u32,
    consecutive_tool_errors: HashMap<String, u32>,
    last_fired_round: HashMap<&'static str, u32>,
}

impl GuardrailMonitor {
    pub fn new(post_draw_mode: bool) -> Self {
        Self {
            post_draw_mode,
            ..Self::default()
        }
    }

    pub fn observe_round(
        &mut self,
        calls: &[(&str, &Value, bool)], // (tool_name, input, is_error)
    ) -> Option<MidTurnSystemUpdate> {
        self.round += 1;
        let mut warnings: Vec<(&'static str, &'static str)> = Vec::new();

        for &(name, input, is_error) in calls {
            if is_error {
                let cnt = self
                    .consecutive_tool_errors
                    .entry(name.to_string())
                    .or_insert(0);
                *cnt += 1;
                if *cnt >= 2 {
                    warnings.push((
                        "repeated_tool_error",
                        "同一工具已连续多次调用失败，请先核对报错与参数 Schema，不要重复提交相同错误参数；必要时改用其他工具或向用户确认。",
                    ));
                }
            } else {
                self.consecutive_tool_errors.remove(name);
            }

            match name {
                "ReadImage" if !is_error => {
                    self.consecutive_nai_without_review = 0;
                }
                "NovelAI" => {
                    if !is_error {
                        self.consecutive_nai_without_review += 1;
                        if self.consecutive_nai_without_review >= 3 {
                            warnings.push((
                                "blind_regen",
                                "已连续多次调用 `NovelAI` 出图且未进行 `ReadImage` 目视审图。请先调用 `ReadImage` 检查已生成画面的构图、坐标与缺陷，再有针对性地调整坐标或局部修补，避免盲目抽卡。",
                            ));
                        }
                    }
                    if self.post_draw_mode {
                        if let Some(uc) = input.get("uc").and_then(Value::as_str) {
                            if !uc.trim().is_empty() {
                                warnings.push((
                                    "post_draw_global_uc",
                                    "当前处于后期手绘气泡（PostDraw）模式：调用 `NovelAI` 时必须省略全局 `uc` 字段以原样继承生图室画风基底，严禁自行传入或篡改全局 `uc`。",
                                ));
                            }
                        }
                    }
                }
                "ComicTypeset" => {
                    let action = input.get("action").and_then(Value::as_str).unwrap_or("");
                    if action == "grid" && !is_error {
                        self.seen_comic_grid = true;
                    } else if action == "draw_bubbles" {
                        if !self.seen_comic_grid {
                            warnings.push((
                                "typeset_without_grid",
                                "调用 `ComicTypeset(action: \"draw_bubbles\")` 前应先调用 `ComicTypeset(action: \"grid\")` 观察归一化坐标网格，确保气泡避开人脸、私处与关键细节。",
                            ));
                        }
                        if has_manual_bubble_sizing(input) {
                            warnings.push((
                                "typeset_manual_sizing",
                                "绘制气泡时默认请省略 `width` / `height` / `font_size`，交由系统以全页统一字号自动紧贴文字生成紧凑气泡，避免字过小或大块留白。",
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        let mut active_lines: Vec<&'static str> = Vec::new();
        for (key, msg) in warnings {
            let can_fire = self
                .last_fired_round
                .get(key)
                .map(|&last| self.round.saturating_sub(last) >= COOLDOWN_ROUNDS)
                .unwrap_or(true);
            if can_fire {
                self.last_fired_round.insert(key, self.round);
                active_lines.push(msg);
            }
        }

        if active_lines.is_empty() {
            return None;
        }

        let body = active_lines
            .into_iter()
            .map(|l| format!("- {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        Some(MidTurnSystemUpdate {
            text: format!("<system_guardrail>\n请立即遵守以下运行期纠偏约束：\n{body}\n</system_guardrail>"),
            added_tools: Vec::new(),
            removed_tool_names: Vec::new(),
            reason: MidTurnUpdateReason::Guardrail,
        })
    }
}

fn has_manual_bubble_sizing(input: &Value) -> bool {
    let Some(bubbles) = input.get("bubbles").and_then(Value::as_array) else {
        return false;
    };
    bubbles.iter().any(|b| {
        b.get("width").and_then(Value::as_f64).is_some()
            || b.get("height").and_then(Value::as_f64).is_some()
            || b.get("font_size").and_then(Value::as_f64).is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_uc_mutation_with_cooldown() {
        let mut mon = GuardrailMonitor::new(true);
        let bad_nai = json!({
            "prompt": "1girl, 1boy",
            "uc": "speech bubble"
        });
        let upd = mon
            .observe_round(&[("NovelAI", &bad_nai, false)])
            .expect("should fire guardrail");
        assert_eq!(upd.reason, MidTurnUpdateReason::Guardrail);
        assert!(upd.text.contains("全局 `uc`"));

        // Immediate next round is within cooldown.
        assert!(mon.observe_round(&[("NovelAI", &bad_nai, false)]).is_none());
    }

    #[test]
    fn detects_typeset_without_grid() {
        let mut mon = GuardrailMonitor::new(true);
        let bad_draw = json!({
            "action": "draw_bubbles",
            "bubbles": [{ "x": 0.2, "y": 0.2, "width": 0.3, "text": "啊" }]
        });
        let upd = mon
            .observe_round(&[("ComicTypeset", &bad_draw, false)])
            .expect("should warn");
        assert!(upd.text.contains("grid"));
        assert!(upd.text.contains("width"));
    }
}
