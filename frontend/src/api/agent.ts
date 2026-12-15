import { call } from "./client";

export type ModelParamSettings = {
  temperature?: number | null;
  topP?: number | null;
  maxTokens?: number | null;
  frequencyPenalty?: number | null;
  presencePenalty?: number | null;
  thinkingEnabled?: boolean | null;
  thinkingEffort?: string | null;
  persona?: string | null;
  nsfwInputMode?: boolean;
  projectId?: string | null;
};

export type ModelServiceModel = {
  id: string;
  name: string;
  group: string;
  capabilities: string[];
  contextWindow?: number | null;
  maxOutputTokens?: number | null;
  inputModalities?: string[] | null;
  outputModalities?: string[] | null;
  routeProviders?: string[];
};

export type PublicModelProvider = {
  id: string;
  name: string;
  sdk: string;
  endpoint: string;
  hasApiKey: boolean;
  keyHint: string;
  keyKind?: "api_key" | "service_account" | "";
  serviceAccountEmail?: string | null;
  enabled: boolean;
  contextCacheEnabled: boolean;
  safetyThreshold?: string | null;
  paygo?: string | null;
  models: ModelServiceModel[];
};

export type RemoteModelInfo = {
  id: string;
  name?: string | null;
  context_window?: number | null;
  max_output_tokens?: number | null;
  capabilities?: string[];
  input_modalities?: string[] | null;
  output_modalities?: string[] | null;
};

export type ToolReturnMode = "filter" | "whitelist";

export type ToolCustomConfig = {
  descriptionOverride?: string | null;
  disabledParams?: string[];
  paramDescriptions?: Record<string, string>;
  paramDefaults?: Record<string, unknown>;
  lockedParams?: string[];
  returnImages?: boolean | null;
  returnMode?: ToolReturnMode;
  disabledReturnFields?: string[];
  allowedReturnFields?: string[];
  extraReturnNote?: string | null;
};

export type ToolOutputFieldDto = {
  key: string;
  label: string;
  description: string;
};

export type AgentSettings = {
  defaultProviderId: string;
  defaultModel: string;
  quickProviderId: string;
  quickModel: string;
  systemPrompt: string;
  historyTurns: number;
  defaultParams: ModelParamSettings;
  disabledTools: string[];
  toolDescriptions: Record<string, string>;
  toolConfigs?: Record<string, ToolCustomConfig>;
  maxRetries: number;
};

export type AgentSession = {
  id: string;
  title: string;
  providerId?: string | null;
  model?: string | null;
  agentType: string;
  systemPrompt: string;
  historyTurns: number;
  llmParams: ModelParamSettings;
  parentSessionId?: string | null;
  isTemporary: boolean;
  contextWindow?: number | null;
  contextWindowUsed: number;
  createdAt: number;
  updatedAt: number;
};

export type AgentSessionSummary = {
  id: string;
  title: string;
  providerId?: string | null;
  model?: string | null;
  agentType: string;
  updatedAt: number;
  createdAt: number;
  messageCount: number;
};

export type AgentAttachment = {
  id: string;
  sessionId: string;
  messageId?: string | null;
  role: string;
  mime: string;
  relPath: string;
  blobHash?: string | null;
  url: string;
  width?: number | null;
  height?: number | null;
  bytes: number;
  ord: number;
  createdAt: number;
};

export type SystemUpdateReason =
  | "mode_switch"
  | "setting_change"
  | "stage_transition"
  | "skill_mount"
  | "guardrail"
  | "image_review";

export type MidTurnSystemUpdateDto = {
  reason: SystemUpdateReason | string;
  text: string;
  addedTools?: Array<{ name: string } | string>;
  removedToolNames?: string[];
};

export type AssistantBlock =
  | { type: "thinking"; content: string; started_at?: number; duration_ms?: number }
  | { type: "text"; content: string }
  | {
      type: "system_update";
      id?: string;
      reason: SystemUpdateReason | string;
      text: string;
      addedTools?: string[];
      removedToolNames?: string[];
    }
  | {
      type: "tool_use";
      id: string;
      tool: string;
      input: Record<string, unknown>;
      output?: unknown;
      status: "pending" | "running" | "success" | "error";
      is_error?: boolean;
    };

export type AgentMessage = {
  id: string;
  sessionId: string;
  role: "user" | "assistant" | "error";
  text?: string | null;
  params: {
    model?: string;
    provider?: string;
    blocks?: AssistantBlock[];
    thinking_content?: string;
    usage?: {
      prompt_tokens?: number | null;
      completion_tokens?: number | null;
      total_tokens?: number | null;
      last_prompt_tokens?: number | null;
      cache_read_tokens?: number | null;
      cache_creation_tokens?: number | null;
    };
    timing?: {
      ttft_ms?: number | null;
      total_ms?: number | null;
      tps?: number | null;
    };
    compaction?: boolean;
    manual?: boolean;
    triggerTokens?: number;
    compactedMessages?: number;
    interrupted?: boolean;
    cancelled?: boolean;
    pre_system_updates?: MidTurnSystemUpdateDto[];
  };
  attachments: AgentAttachment[];
  createdAt: number;
};

export type SessionWithMessages = {
  session: AgentSession;
  messages: AgentMessage[];
};

export type AgentToolSpecDto = {
  name: string;
  description: string;
  builtinDescription: string;
  readOnly: boolean;
  disabled: boolean;
  schema: Record<string, unknown>;
  supportsImageReturn: boolean;
  outputFields: ToolOutputFieldDto[];
  config: ToolCustomConfig;
};

export type AgentSummaryDto = {
  agentType: string;
  name: string;
  whenToUse: string;
  builtin: boolean;
  tools: string[];
};

export type CustomAgent = {
  agentType: string;
  name: string;
  whenToUse: string;
  systemPrompt: string;
  model?: string | null;
  tools: string[];
  createdAt: number;
  updatedAt: number;
};

export type SkillSummary = {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  alwaysOn: boolean;
  tags: string[];
  resourceFiles: string[];
  dirPath: string;
  updatedAt: number;
};

export type SkillDetail = {
  summary: SkillSummary;
  body: string;
  rawContent: string;
};

export type AskUserOption = {
  id?: string;
  label: string;
  text?: string;
};

export type AskUserQuestion = {
  id?: string;
  prompt: string;
  options: AskUserOption[];
};

export type PendingAskUser = {
  sessionId: string;
  promptId: string;
  questions: AskUserQuestion[];
};

export type AgentUsageTotals = {
  messages: number;
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  avgTtftMs?: number | null;
  avgTps?: number | null;
};

export type AgentModelUsageStat = {
  model: string;
  provider: string;
  messages: number;
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  avgTtftMs?: number | null;
  avgTps?: number | null;
};

export type AgentDailyUsageStat = {
  date: string;
  messages: number;
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
  cacheReadTokens: number;
};

export type AgentSessionUsageStat = {
  sessionId: string;
  title: string;
  messages: number;
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
  cacheReadTokens: number;
  lastActiveAt: number;
};

export type AgentUsageStats = {
  days?: number | null;
  totals: AgentUsageTotals;
  currentSession?: AgentSessionUsageStat | null;
  byModel: AgentModelUsageStat[];
  byDay: AgentDailyUsageStat[];
  bySession: AgentSessionUsageStat[];
};

export type WithdrawChangeSummary = {
  toolName: string;
  opKind: string;
  summary: string;
};

export type WithdrawPreview = {
  messageId: string;
  removedMessageCount: number;
  removedTurnCount: number;
  hasWorkbenchChanges: boolean;
  changes: WithdrawChangeSummary[];
};

export type WithdrawResult = {
  text: string;
  attachments: AgentAttachment[];
  snapshotId: string;
  rolledBackWorkbench: boolean;
  rollbackApplied: number;
  rollbackWarnings: string[];
  studioRestore?: { tabId?: string; form?: unknown } | null;
};

export type AgentSnapshotSummary = {
  id: string;
  sessionId: string;
  label: string;
  triggerKind: "auto_withdraw" | "manual" | "auto_before_restore" | string;
  anchorMessageId?: string | null;
  messageCount: number;
  workbenchChangeCount: number;
  rolledBackWorkbench: boolean;
  createdAt: number;
};

export type RestoreSnapshotResult = {
  session: SessionWithMessages;
  backupSnapshotId: string;
  restoredWorkbench: boolean;
  restoreApplied: number;
  restoreWarnings: string[];
  studioRestore?: { tabId?: string; form?: unknown } | null;
};

export const agentApi = {
  getSettings: () => call<{ settings: AgentSettings }>("agent_get_settings").then((r) => r.settings),
  putSettings: (patch: Record<string, unknown>) =>
    call<{ settings: AgentSettings }>("agent_put_settings", { patch }).then((r) => r.settings),
  listProviders: () => call<{ providers: PublicModelProvider[] }>("agent_list_providers").then((r) => r.providers),
  saveProvider: (id: string | null, patch: Record<string, unknown>) =>
    call<{ provider: PublicModelProvider; providers: PublicModelProvider[] }>("agent_save_provider", { id, patch }),
  deleteProvider: (id: string) =>
    call<{ providers: PublicModelProvider[] }>("agent_delete_provider", { id }).then((r) => r.providers),
  fetchModels: (args: { providerId?: string | null; sdk: string; endpoint: string; apiKey?: string | null }) =>
    call<{ models: RemoteModelInfo[] }>("agent_fetch_models", {
      providerId: args.providerId ?? null,
      sdk: args.sdk,
      endpoint: args.endpoint,
      apiKey: args.apiKey ?? null,
    }).then((r) => r.models),
  listTools: () => call<{ tools: AgentToolSpecDto[] }>("agent_list_tools").then((r) => r.tools),
  listAgents: () => call<{ agents: AgentSummaryDto[]; customAgents: CustomAgent[] }>("agent_list_agents"),
  saveCustomAgent: (args: {
    agentType?: string | null;
    name: string;
    whenToUse?: string;
    systemPrompt?: string;
    model?: string | null;
    tools?: string[];
  }) =>
    call<{ agent: CustomAgent }>("agent_save_custom_agent", {
      args: {
        agentType: args.agentType ?? null,
        name: args.name,
        whenToUse: args.whenToUse ?? "",
        systemPrompt: args.systemPrompt ?? "",
        model: args.model ?? null,
        tools: args.tools ?? [],
      },
    }).then((r) => r.agent),
  deleteCustomAgent: (agentType: string) => call<{ ok: boolean }>("agent_delete_custom_agent", { agentType }),

  listSkills: () => call<{ rootDir: string; skills: SkillSummary[] }>("agent_list_skills"),
  getSkill: (skillId: string) =>
    call<{ skill: SkillDetail }>("agent_get_skill", { skillId }).then((r) => r.skill),
  saveSkill: (args: {
    id: string;
    name: string;
    description: string;
    enabled: boolean;
    alwaysOn: boolean;
    tags: string[];
    body: string;
  }) => call<{ skill: SkillDetail }>("agent_save_skill", { args }).then((r) => r.skill),
  deleteSkill: (skillId: string) => call<{ ok: boolean }>("agent_delete_skill", { skillId }),
  readSkillResource: (skillId: string, resourcePath: string) =>
    call<{ content: string }>("agent_read_skill_resource", { skillId, resourcePath }).then((r) => r.content),
  saveSkillResource: (skillId: string, resourcePath: string, content: string) =>
    call<{ skill: SkillDetail }>("agent_save_skill_resource", { skillId, resourcePath, content }).then((r) => r.skill),
  deleteSkillResource: (skillId: string, resourcePath: string) =>
    call<{ skill: SkillDetail }>("agent_delete_skill_resource", { skillId, resourcePath }).then((r) => r.skill),
  openSkillsDir: () => call<{ ok: boolean; rootDir: string }>("agent_open_skills_dir"),

  listSessions: () => call<{ sessions: AgentSessionSummary[] }>("agent_list_sessions").then((r) => r.sessions),
  usageStats: (args?: { days?: number | null; sessionId?: string | null }) =>
    call<AgentUsageStats>("agent_usage_stats", {
      days: args?.days ?? null,
      sessionId: args?.sessionId ?? null,
    }),
  createSession: (args?: { title?: string; providerId?: string; model?: string; agentType?: string }) =>
    call<{ session: AgentSession }>("agent_create_session", {
      title: args?.title ?? null,
      providerId: args?.providerId ?? null,
      model: args?.model ?? null,
      agentType: args?.agentType ?? null,
    }).then((r) => r.session),
  loadSession: (id: string) => call<SessionWithMessages>("agent_load_session", { id }),
  renameSession: (id: string, title: string) => call<{ ok: boolean }>("agent_rename_session", { id, title }),
  deleteSession: (id: string) => call<{ ok: boolean }>("agent_delete_session", { id }),
  updateSessionModel: (args: {
    id: string;
    providerId?: string | null;
    model?: string | null;
    agentType?: string | null;
    llmParams?: ModelParamSettings | null;
  }) =>
    call<{ session: AgentSession }>("agent_update_session_model", {
      id: args.id,
      providerId: args.providerId ?? null,
      model: args.model ?? null,
      agentType: args.agentType ?? null,
      llmParams: args.llmParams ?? null,
    }).then((r) => r.session),
  deleteMessage: (id: string) => call<{ ok: boolean }>("agent_delete_message", { id }),
  editMessage: (id: string, text: string) => call<{ ok: boolean }>("agent_edit_message", { id, text }),
  previewWithdraw: (sessionId: string, messageId: string) =>
    call<WithdrawPreview>("agent_preview_withdraw", { sessionId, messageId }),
  withdrawMessage: (
    sessionId: string,
    messageId: string,
    rollbackWorkbench = false,
    studioState?: unknown,
  ) =>
    call<WithdrawResult>("agent_withdraw_message", {
      sessionId,
      messageId,
      rollbackWorkbench,
      studioState: studioState ?? null,
    }),
  listSnapshots: (sessionId: string) =>
    call<{ snapshots: AgentSnapshotSummary[] }>("agent_list_snapshots", { sessionId }).then(
      (r) => r.snapshots,
    ),
  createSnapshot: (sessionId: string, label?: string, studioState?: unknown) =>
    call<{ snapshot: AgentSnapshotSummary }>("agent_create_snapshot", {
      sessionId,
      label: label ?? null,
      studioState: studioState ?? null,
    }).then((r) => r.snapshot),
  restoreSnapshot: (
    sessionId: string,
    snapshotId: string,
    restoreWorkbench = false,
    currentStudioState?: unknown,
  ) =>
    call<RestoreSnapshotResult>("agent_restore_snapshot", {
      sessionId,
      snapshotId,
      restoreWorkbench,
      currentStudioState: currentStudioState ?? null,
    }),
  deleteSnapshot: (sessionId: string, snapshotId: string) =>
    call<{ ok: boolean }>("agent_delete_snapshot", { sessionId, snapshotId }),
  uploadAttachment: (sessionId: string, mime: string, bytes: Uint8Array) =>
    call<{ attachment: AgentAttachment }>("agent_upload_attachment", {
      sessionId,
      mime,
      bytes: Array.from(bytes),
    }).then((r) => r.attachment),
  attachBlob: (sessionId: string, blobHash: string) =>
    call<{ attachment: AgentAttachment }>("agent_attach_blob", { sessionId, blobHash }).then((r) => r.attachment),
  sendMessage: (sessionId: string, prompt: string, attachmentIds: string[] = []) =>
    call<{ userMessage: AgentMessage; assistantMessage: AgentMessage }>("agent_send_message", {
      sessionId,
      prompt,
      attachmentIds,
    }),
  regenerate: (sessionId: string, userMessageId: string) =>
    call<{ userMessage: AgentMessage; assistantMessage: AgentMessage }>("agent_regenerate", {
      sessionId,
      userMessageId,
    }),
  cancel: (sessionId: string) => call<{ ok: boolean }>("agent_cancel", { sessionId }),
  compactSession: (sessionId: string) =>
    call<{ message: AgentMessage }>("agent_compact_session", { sessionId }).then((r) => r.message),
  answerAskUser: (args: {
    sessionId?: string | null;
    promptId: string;
    answer: string;
    items?: Array<{ prompt: string; answer: string }>;
  }) =>
    call<{ ok: boolean }>("agent_answer_ask_user", {
      sessionId: args.sessionId ?? null,
      promptId: args.promptId,
      answer: args.answer,
      items: args.items ?? [],
    }),
  replyStudioRpc: (args: { requestId: string; ok: boolean; data?: unknown; error?: string }) =>
    call<{ delivered: boolean }>("agent_reply_studio_rpc", {
      requestId: args.requestId,
      ok: args.ok,
      data: args.data ?? null,
      error: args.error ?? null,
    }),
};
