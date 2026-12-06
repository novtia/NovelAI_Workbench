/**
 * Vertex AI 配置解析、拼装与服务账号 JSON 校验工具（移植自 MoyanAgent）。
 */

export const VERTEX_DEFAULT_LOCATION = "global";

/** 仅 global 与多区域 us / eu 提供最新 Gemini 模型；兼容用户手动填写的区域。 */
export const VERTEX_LOCATIONS = ["global", "us", "eu"] as const;

const VERTEX_GENERATE_SUFFIX = "publishers/google/models/{model}:generateContent";
const VERTEX_TOKEN_URI = "https://oauth2.googleapis.com/token";

export const VERTEX_SAFETY_LEVELS = [
  { value: "", label: "默认（跟随 Vertex）" },
  { value: "off", label: "关闭过滤器（OFF）" },
  { value: "none", label: "不拦截（BLOCK_NONE）" },
  { value: "high", label: "宽松（仅拦高风险）" },
  { value: "medium", label: "标准" },
  { value: "low", label: "严格" },
] as const;

export const VERTEX_PAYGO_MODES = [
  { value: "", label: "标准 PayGo" },
  { value: "priority", label: "Priority（预配优先）" },
  { value: "priority_only", label: "仅 Priority PayGo" },
] as const;

export const SDK_DEFAULT_ENDPOINTS: Record<string, string> = {
  openai: "https://api.openai.com/v1/chat/completions",
  "openai-responses": "https://api.openai.com/v1/responses",
  claude: "https://api.anthropic.com/v1/messages",
  gemini: "https://generativelanguage.googleapis.com/v1beta",
  "gemini-interactions":
    "https://generativelanguage.googleapis.com/v1beta/interactions:createPerUserQuota",
  vertex:
    "https://aiplatform.googleapis.com/v1/projects/{project}/locations/global/publishers/google/models/{model}:generateContent",
  grok: "https://api.x.ai/v1/chat/completions",
};

export function normalizeProviderSdk(sdk?: string | null): string {
  const normalized = (sdk ?? "").trim().toLowerCase();
  if (!normalized) return "openai";
  if (
    normalized === "vertex-ai" ||
    normalized === "vertexai" ||
    normalized === "google-vertex"
  ) {
    return "vertex";
  }
  return normalized;
}

export function isVertexSdk(sdk?: string | null): boolean {
  return normalizeProviderSdk(sdk) === "vertex";
}

/** 构造 Vertex generateContent URL。project 为空时保留 `{project}` 占位符，便于后端拦截提示。 */
export function composeVertexEndpoint(project: string, location: string): string {
  const loc = (location.trim() || VERTEX_DEFAULT_LOCATION).replace(/^\/+|\/+$/g, "");
  const proj = project.trim() || "{project}";
  const lower = loc.toLowerCase();
  const host =
    lower === "global"
      ? "https://aiplatform.googleapis.com"
      : lower === "us" || lower === "eu"
        ? `https://aiplatform.${lower}.rep.googleapis.com`
        : `https://${loc}-aiplatform.googleapis.com`;
  return `${host}/v1/projects/${proj}/locations/${loc}/${VERTEX_GENERATE_SUFFIX}`;
}

export function parseVertexEndpoint(endpoint?: string | null): {
  project: string;
  location: string;
} {
  const e = (endpoint ?? "").trim();
  const path = e.match(/\/projects\/([^/]+)\/locations\/([^/]+)\//i);
  const locHost = e.match(/^https?:\/\/([a-z0-9-]+)-aiplatform\.googleapis\.com/i);
  let project = path?.[1] ?? "";
  let location = path?.[2] ?? "";
  if (project === "{project}") project = "";
  if (location === "{location}") location = "";
  const multiHost = e.match(/^https?:\/\/aiplatform\.(us|eu)\.rep\.googleapis\.com/i);
  if (!location && multiHost) location = multiHost[1].toLowerCase();
  if (!location && locHost) location = locHost[1];
  if (!location && /:\/\/aiplatform\.googleapis\.com/i.test(e)) {
    location = VERTEX_DEFAULT_LOCATION;
  }
  return {
    project,
    location: location || VERTEX_DEFAULT_LOCATION,
  };
}

export type VertexServiceAccountParse =
  | { ok: true; clientEmail: string; projectId: string; json: string }
  | { ok: false; error: string };

function normalizeVertexSecret(raw: string): string {
  return raw.replace(/^\uFEFF/, "").trim();
}

export function looksLikeVertexServiceAccountDraft(raw: string): boolean {
  return normalizeVertexSecret(raw).startsWith("{");
}

export function parseVertexServiceAccount(raw: string): VertexServiceAccountParse {
  const trimmed = normalizeVertexSecret(raw);
  if (!trimmed.startsWith("{")) {
    return { ok: false, error: "Vertex 服务账号 JSON 无法解析。" };
  }
  let value: unknown;
  try {
    value = JSON.parse(trimmed);
  } catch {
    return { ok: false, error: "Vertex 服务账号 JSON 无法解析。" };
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return { ok: false, error: "Vertex 服务账号 JSON 无法解析。" };
  }
  const record = value as Record<string, unknown>;
  if (record.type !== "service_account") {
    return {
      ok: false,
      error: "Vertex 密钥不是服务账号 JSON（type 须为 service_account）。",
    };
  }
  const clientEmail =
    typeof record.client_email === "string" ? record.client_email.trim() : "";
  if (!clientEmail) {
    return { ok: false, error: "Vertex 服务账号 JSON 缺少 client_email。" };
  }
  const privateKey = typeof record.private_key === "string" ? record.private_key : "";
  if (
    !privateKey.includes("BEGIN PRIVATE KEY") &&
    !privateKey.includes("BEGIN RSA PRIVATE KEY")
  ) {
    return { ok: false, error: "Vertex 服务账号 JSON 缺少 private_key。" };
  }
  if (typeof record.token_uri === "string" && record.token_uri.trim()) {
    if (record.token_uri.trim() !== VERTEX_TOKEN_URI) {
      return {
        ok: false,
        error: "Vertex 服务账号 token_uri 仅支持 https://oauth2.googleapis.com/token。",
      };
    }
  }
  const projectId =
    typeof record.project_id === "string" ? record.project_id.trim() : "";
  return { ok: true, clientEmail, projectId, json: trimmed };
}

/** 若当前 Vertex 地址尚未填写项目 ID，则自动用服务账号 JSON 中的 project_id 填充。 */
export function endpointWithVertexServiceAccountProject(
  endpoint: string,
  projectId: string,
): string {
  const project = projectId.trim();
  if (!project) return endpoint;
  const parsed = parseVertexEndpoint(endpoint);
  if (parsed.project) return endpoint;
  return composeVertexEndpoint(project, parsed.location);
}
