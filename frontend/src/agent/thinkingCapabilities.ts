/**
 * 各供应商 SDK / 端点 / 模型的思考（Thinking / Reasoning）能力定义。
 * 与后端 `parameters.rs`、`claude.rs`、`gemini.rs` 保持严格一致。
 */

import type { PublicModelProvider } from "@/api/agent";

export type ThinkingEffortOption = {
  id: string;
  label: string;
};

export type ThinkingControlSpec =
  | { mode: "none" }
  | { mode: "toggle"; fieldHint: string }
  | {
      mode: "effort";
      defaultEffort: string;
      fieldHint: string;
      options: ThinkingEffortOption[];
    };

const DEFAULT_OPT: ThinkingEffortOption = { id: "default", label: "默认" };

function geminiVersion(model: string): [number, number] | null {
  const id = model.toLowerCase();
  const idx = id.indexOf("gemini-");
  if (idx < 0) return null;
  const rest = id.slice(idx + "gemini-".length);
  const m = rest.match(/^(\d+)(?:\.(\d+))?/);
  if (!m) return null;
  return [Number(m[1]), m[2] ? Number(m[2]) : 0];
}

function isGeminiMediaModel(model: string): boolean {
  const m = model.toLowerCase();
  return m.includes("image") || m.includes("imagen") || m.includes("veo");
}

function isOpenRouterEndpoint(ep: string): boolean {
  return ep.toLowerCase().includes("openrouter.ai");
}

function isDeepSeekEndpoint(ep: string): boolean {
  const e = ep.toLowerCase();
  return e.includes("deepseek.com") || e.includes("deepseek.ai");
}

function isVolcengineEndpoint(ep: string): boolean {
  const e = ep.toLowerCase();
  return (
    e.includes("volces.com") ||
    e.includes("volcengine.com") ||
    e.includes("volcengine.cn") ||
    e.includes("bytepluses.com") ||
    e.includes("byteplus.com")
  );
}

function isMoonshotEndpoint(ep: string): boolean {
  const e = ep.toLowerCase();
  return (
    e.includes("moonshot.cn") ||
    e.includes("moonshot.ai") ||
    e.includes("kimi.com") ||
    e.includes("kimi.ai")
  );
}

function isKimiK3Model(model: string): boolean {
  const m = model.trim().toLowerCase();
  return m.includes("kimi-k3") || m.includes("kimi-k4");
}

function normalizeSdk(sdk?: string | null): string {
  const s = (sdk || "").trim().toLowerCase();
  if (!s || s === "openrouter" || s === "deepseek") return "openai";
  if (s === "vertex-ai" || s === "vertexai" || s === "google-vertex") return "vertex";
  return s;
}

export function getThinkingControlSpec(
  provider: Pick<PublicModelProvider, "sdk" | "endpoint"> | undefined,
  modelId: string,
): ThinkingControlSpec {
  if (!provider) return { mode: "none" };
  const sdk = normalizeSdk(provider.sdk);
  const endpoint = provider.endpoint || "";
  const model = modelId || "";

  if (sdk === "grok") {
    return { mode: "none" };
  }

  if (sdk === "local") {
    return { mode: "toggle", fieldHint: "本地模型思考开关" };
  }

  if (sdk === "gemini" || sdk === "gemini-interactions" || sdk === "vertex") {
    if (isGeminiMediaModel(model)) {
      return { mode: "none" };
    }
    const ver = geminiVersion(model);
    if (ver && ver[0] >= 3) {
      return {
        mode: "effort",
        defaultEffort: "default",
        fieldHint: "thinkingConfig.thinkingLevel",
        options: [
          DEFAULT_OPT,
          { id: "minimal", label: "minimal" },
          { id: "low", label: "low" },
          { id: "medium", label: "medium" },
          { id: "high", label: "high" },
          { id: "xhigh", label: "xhigh" },
        ],
      };
    }
    return {
      mode: "effort",
      defaultEffort: "default",
      fieldHint: "thinkingConfig.thinkingBudget",
      options: [
        DEFAULT_OPT,
        { id: "auto", label: "自动 (-1)" },
        { id: "off", label: "关闭 (0)" },
        { id: "low", label: "low (2k)" },
        { id: "medium", label: "medium (8k)" },
        { id: "high", label: "high (24k)" },
        { id: "max", label: "max (32k)" },
      ],
    };
  }

  if (sdk === "claude") {
    return {
      mode: "effort",
      defaultEffort: "default",
      fieldHint: "thinking (adaptive/budget) + output_config.effort",
      options: [
        DEFAULT_OPT,
        { id: "low", label: "low" },
        { id: "medium", label: "medium" },
        { id: "high", label: "high" },
        { id: "xhigh", label: "xhigh" },
        { id: "max", label: "max" },
      ],
    };
  }

  if (sdk === "openai-responses") {
    if (isVolcengineEndpoint(endpoint)) {
      return {
        mode: "effort",
        defaultEffort: "default",
        fieldHint: "thinking.type + reasoning.effort",
        options: [
          DEFAULT_OPT,
          { id: "minimal", label: "minimal" },
          { id: "low", label: "low" },
          { id: "medium", label: "medium" },
          { id: "high", label: "high" },
          { id: "max", label: "max" },
        ],
      };
    }
    return {
      mode: "effort",
      defaultEffort: "default",
      fieldHint: "reasoning.effort",
      options: [
        DEFAULT_OPT,
        { id: "none", label: "none" },
        { id: "minimal", label: "minimal" },
        { id: "low", label: "low" },
        { id: "medium", label: "medium" },
        { id: "high", label: "high" },
        { id: "xhigh", label: "xhigh" },
      ],
    };
  }

  // OpenAI Chat Completions 及兼容端点
  if (isOpenRouterEndpoint(endpoint)) {
    return {
      mode: "effort",
      defaultEffort: "default",
      fieldHint: "reasoning.effort",
      options: [
        DEFAULT_OPT,
        { id: "none", label: "none" },
        { id: "minimal", label: "minimal" },
        { id: "low", label: "low" },
        { id: "medium", label: "medium" },
        { id: "high", label: "high" },
        { id: "xhigh", label: "xhigh" },
        { id: "max", label: "max" },
      ],
    };
  }

  if (isDeepSeekEndpoint(endpoint)) {
    return {
      mode: "effort",
      defaultEffort: "default",
      fieldHint: "thinking.type + reasoning_effort",
      options: [
        DEFAULT_OPT,
        { id: "none", label: "none" },
        { id: "low", label: "low" },
        { id: "high", label: "high" },
        { id: "max", label: "max" },
      ],
    };
  }

  if (isMoonshotEndpoint(endpoint)) {
    if (isKimiK3Model(model)) {
      return {
        mode: "effort",
        defaultEffort: "default",
        fieldHint: "reasoning_effort",
        options: [
          DEFAULT_OPT,
          { id: "low", label: "low" },
          { id: "high", label: "high" },
          { id: "max", label: "max" },
        ],
      };
    }
    return {
      mode: "toggle",
      fieldHint: "thinking.type (enabled / disabled)",
    };
  }

  if (isVolcengineEndpoint(endpoint)) {
    return {
      mode: "effort",
      defaultEffort: "default",
      fieldHint: "thinking.type + reasoning_effort",
      options: [
        DEFAULT_OPT,
        { id: "minimal", label: "minimal" },
        { id: "low", label: "low" },
        { id: "medium", label: "medium" },
        { id: "high", label: "high" },
        { id: "max", label: "max" },
      ],
    };
  }

  return {
    mode: "effort",
    defaultEffort: "default",
    fieldHint: "reasoning_effort",
    options: [
      DEFAULT_OPT,
      { id: "none", label: "none" },
      { id: "minimal", label: "minimal" },
      { id: "low", label: "low" },
      { id: "medium", label: "medium" },
      { id: "high", label: "high" },
      { id: "xhigh", label: "xhigh" },
    ],
  };
}

export function resolveEffortForSpec(
  spec: ThinkingControlSpec,
  savedEffort?: string | null,
): string {
  if (spec.mode !== "effort") return "default";
  const normalized = (savedEffort || "").trim().toLowerCase();
  if (!normalized || normalized === "default") return spec.defaultEffort;
  if (spec.options.some((o) => o.id === normalized)) return normalized;
  return spec.defaultEffort;
}
